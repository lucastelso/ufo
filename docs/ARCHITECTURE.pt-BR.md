# Arquitetura do ufo

[English](ARCHITECTURE.md) | **Português (Brasil)**

Decisões de arquitetura (ADRs), contrato D-Bus e modelo de ameaças. Os achados de hardware que
motivam cada decisão estão em `HARDWARE_DISCOVERY.pt-BR.md`; a relação com o AWCC está em
`AWCC_PARITY.pt-BR.md`.

## 1. Visão geral

```text
 Sessão do usuário (sem privilégios)               root — ufod.service (systemd, sandbox)
 ┌──────────────┐  ┌──────────────┐               ┌─────────────────────────────────────────────┐
 │ ufoctl (CLI) │  │ ufo-gui      │  D-Bus de     │ ufod                                        │
 │              │  │ (Tauri v2)   │──sistema─────▶│  zbus ─▶ polkit ─▶ validação (ufo-core)     │
 └──────────────┘  └──────────────┘  io.github.   │              │                              │
                                     lucastelso.  │              ▼                              │
                                     Ufo1         │  ator de hardware (serializa todo o I/O)    │
                                                  │   ├─ ufo-hal/sysfs: hwmon, powercap,        │
                                                  │   │   platform-profile, intel_pstate        │
                                                  │   └─ ufo-hal/nvml: libnvidia-ml.so.1        │
                                                  │  sampler 1 Hz ─▶ ring buffer ─▶ sinal Sample│
                                                  │              └─▶ ufo-telemetry (SQLite WAL) │
                                                  │  watchdog · experimentos · reconciliador    │
                                                  └─────────────────────────────────────────────┘
```

### 1.1 Crates e dependências

| Crate | Depende de | Regras |
|---|---|---|
| `ufo-core` | — | domínio puro, sem I/O; newtypes, política de segurança, portas da HAL (traits), máquinas de estado, DTOs D-Bus (feature `dbus`) |
| `ufo-hal` | `ufo-core` | adaptadores sysfs/NVML; `sysfs_root` injetável; `MockHal` e fixtures atrás da feature `test-support` |
| `ufo-telemetry` | `ufo-core` | ring buffer, SQLite, rollups e retenção; o tempo chega por parâmetro |
| `ufo-daemon` (`ufod`) | core, hal, telemetry | orquestra: D-Bus, polkit, ator de hardware, tarefas periódicas |
| `ufo-cli` (`ufoctl`) | `ufo-core` | cliente D-Bus; recusa rodar como root |
| `ufo-gui` (Tauri) | `ufo-core` | cliente D-Bus; recusa rodar como root |

As bibliotecas usam `thiserror` e os binários usam `anyhow`. `unwrap`/`expect` são proibidos fora
de testes (lint do workspace).

### 1.2 Caminhos em runtime

| Caminho | Dono / modo | Conteúdo |
|---|---|---|
| `/etc/ufo/safety.toml` | root, 0644 | limites duros; editável só como root, nunca via D-Bus |
| `/var/lib/ufo/telemetry.db` | root, 0600 | séries temporais (SQLite WAL) |
| `/var/lib/ufo/profiles/*.toml` | root, 0600 | perfis do usuário e seus estados |
| `/var/lib/ufo/firmware-ceiling.json` | root, 0600 | teto de potência aprendido do firmware, por versão de BIOS |
| `/var/lib/ufo/baseline.json` | root, 0600 | valores do firmware capturados antes da primeira escrita do ufo no boot, + `boot_id` |
| `/var/lib/ufo/last-profile.json` | root, 0600 | último perfil ou ajuste manual que o usuário manteve, candidato à restauração no boot |
| `/var/lib/ufo/fan-curves.json` | root, 0600 | rotações medidas das ventoinhas por boost |
| `/var/lib/ufo/cooling-curves.json` | root, 0600 | curvas de ventoinha desenhadas pelo usuário, em porcentagem da escala de cada ventoinha (`version: 2`) |
| `/var/lib/ufo/fan-hold.json` | root, 0600 | existe enquanto o ufod mantém `custom`; como soltar as ventoinhas |
| `/var/lib/ufo/settings.json` | root, 0600 | escolhas do daemon: "lembrar meu modo" e a tecla G |
| `/var/lib/ufo/experiment.json` | root, 0600 | snapshot do experimento em andamento + `boot_id` |
| `/var/lib/ufo/boot-sentinel.json` | root, 0600 | sentinela da restauração no boot |
| `/usr/lib/systemd/system/ufod.service` | — | unit endurecida |
| `/usr/share/dbus-1/system.d/io.github.lucastelso.Ufo1.conf` | — | política do barramento |
| `/usr/share/dbus-1/system-services/io.github.lucastelso.Ufo1.service` | — | ativação via systemd |
| `/usr/share/polkit-1/actions/io.github.lucastelso.ufo.policy` | — | ações polkit |

## 2. ADRs

Todas aceitas em 2026-12-06.

### ADR-001 — Apenas interfaces do kernel; sem `acpi_call`

- **Contexto:** o AWCC 1.15.0 chama métodos ACPI arbitrários via `acpi_call` usando strings de
  shell. O driver `alienware-wmi` do kernel já expõe perfis (inclusive G-Mode e `custom`), fan
  boost e sensores.
- **Decisão:** usar só interfaces do kernel: classe `platform-profile` (handler `alienware-wmi`,
  localizado por `name`), hwmon, powercap, `intel_pstate` e NVML. Nunca escrever no arquivo
  legado `/sys/firmware/acpi/platform_profile`, que replica a escrita em todos os handlers.
- **Seleção do handler:** `alienware-wmi` quando existir; senão, o único handler, se houver
  exatamente um; com vários handlers desconhecidos, os perfis ficam somente leitura em vez de
  escrever num deles ao acaso. O arquivo legado só é usado em kernels sem a classe.
- **Consequências:** modelos sem suporte do kernel ficam em modo somente leitura; recursos não
  expostos pelo kernel ficam fora até o driver evoluir.

### ADR-002 — Hexagonal, com um ator de hardware

- **Contexto:** várias fontes disputam o hardware: requisições D-Bus, sampler, watchdog,
  reconciliador e eventos de energia.
- **Decisão:** as portas são traits síncronas em `ufo-core` e os adaptadores ficam em `ufo-hal`.
  No daemon, uma thread dedicada (o ator de hardware) é dona da HAL e processa comandos em
  sequência, recebidos por canal. Toda descoberta parte de nomes (`name` em hwmon e
  platform-profile, tipo `Mains` em `power_supply`, vendor PCI), nunca de índices.
- **Consequências:** sem escritas concorrentes, ordem determinística, transações simples. O I/O
  bloqueante (sysfs, FFI NVML) não trava o runtime async.

### ADR-003 — Máquinas de estado puras com tempo injetado

- **Decisão:** Watchdog, Experimento, Reconciliador e BootGuard vivem em `ufo-core` como
  máquinas de estado que recebem `now` e as leituras por parâmetro e devolvem ações.
- **Consequências:** testes determinísticos sem relógio real. O daemon só conecta essas
  máquinas a timers e ao ator.

### ADR-004 — Transação de aplicação ordenada, com rollback

- **Contexto:** suspeita-se que o EC reprograme PL1/PL2 e os boosts ao trocar de perfil
  (confirmação no E1).
- **Decisão:** aplicar nesta ordem:
  1. snapshot do estado atual;
  2. perfil de plataforma;
  3. espera de assentamento (tempo medido no E1);
  4. RAPL;
  5. turbo;
  6. ventoinhas;
  7. GPU.

  Cada escrita é verificada por read-after-write, com tolerância de uma unidade de hardware
  (medida no E3). Em falha, rollback ao snapshot e erro estruturado ao cliente.
- **Consequências:** aplicar um perfil deixa de ser uma sequência de escritas soltas e passa a ser
  uma operação atômica do ponto de vista do usuário.

### ADR-005 — Estratégia para o Intel RAPL

- **Contexto:** coexistem as zonas MSR (`intel-rapl:N`) e MMIO (`intel-rapl-mmio:N`), e o limite
  efetivo é o menor das duas. O `constraint_0_max_power_uw` (55 W) fica abaixo do PL1 de fábrica
  (60 W).
- **Decisão:**
  - Escrever somente na zona MSR. A MMIO é lida como teto externo, e o efetivo exibido é o menor
    das duas.
  - A faixa permitida é a interseção de: piso e teto do `safety.toml`; teto de firmware aprendido
    (o maior valor que o próprio firmware programou, persistido por versão de BIOS), ignorado
    quando `allow_above_factory = true`; e a regra `PL2 ≥ PL1`.
  - `max_power_uw` é informativo, nunca teto.
  - Requisições fora da faixa são rejeitadas, e o erro informa a faixa efetiva (sem clamp
    silencioso).
  - `EACCES`/`EPERM` na escrita viram `LockedByFirmware`/`PermissionDenied`.
  - A ordem de escrita mantém `PL2 ≥ PL1` depois de cada escrita: PL1 primeiro, exceto quando o
    novo PL1 passa do PL2 programado no momento; nesse caso o PL2 vai primeiro.
- **Consequências:** baixar a potência sempre funciona enquanto MMIO ≥ alvo. Se um agente baixar
  a MMIO, isso aparece como teto externo, não como falha do ufo.

### ADR-006 — GPU: NVML carregado em runtime, locked clocks e guarda de RTD3

- **Decisão:**
  - `nvml-wrapper` carrega `libnvidia-ml.so.1` em runtime; sem NVIDIA, a capability
    simplesmente não existe.
  - O power limit precisa caber em `[min, max]` dinâmico ∩ safety. Se retornar `NotSupported` ou
    não tiver efeito (por exemplo, com `nvidia-powerd`), o fallback são locked clocks
    (`set_gpu_locked_clocks`).
  - Antes de qualquer chamada NVML, checar `power/runtime_status` da dGPU no PCI. Se estiver
    `suspended`, não chamar e usar a temperatura do EC (`alienware_wmi/temp2`). Se o estado não
    puder ser lido, falhar fechado: nenhuma chamada NVML.
  - A sessão NVML abre de forma preguiçosa, só com a GPU acordada. Até lá, a porta informa como
    capabilities apenas a identidade PCI. O `discover()` continua sem tocar em driver; o daemon
    anexa a porta da GPU explicitamente com `Discovery::attach_nvml_gpu`.
  - Escritas de power limit são verificadas lendo o limite configurado. Quando o driver não
    consegue informá-lo (a RTX 3050 Laptop responde `N/A`), a escrita é aceita sem verificação e
    registrada no log, como acontece com os locked clocks, que não têm getter no NVML.
  - **Questão em aberto:** se uma sessão NVML aberta impede uma dGPU com RTD3 de suspender. O RTD3
    está desabilitado na máquina de desenvolvimento, então isso exige outra máquina; se impedir,
    a mitigação é fechar a sessão enquanto a GPU estiver ociosa.
- **Consequências:** o controle de GPU continua determinístico em notebooks com Dynamic Boost, e
  a telemetria nunca impede a dGPU de dormir.

### ADR-007 — Agentes externos e reconciliação

- **Contexto:** `awccd`, `thermald --adaptive`, `tuned-ppd` (slider do KDE, troca AC/bateria) e
  `nvidia-powerd` escrevem no mesmo hardware.
- **Decisão:**
  - **Detecção:** pela API D-Bus do systemd (`GetUnit`/`ActiveState`), sem subprocesso.
  - **`awccd` ativo:** o ufod fica em observe-only e recusa escritas.
  - **Platform profile alterado de fora:** padrão `follow`. O ufod registra `ExternalOverride` e
    reaplica os demais knobs do perfil ativo; `reassert` é opcional.
  - **Desvio de RAPL, turbo ou GPU:** reaplica com backoff exponencial. Após N reversões numa
    janela, entra em `Contended { agente }`, para de insistir e sinaliza na UI.
  - Os parâmetros ficam em `[reconcile]` no `safety.toml`.
- **Consequências:** sem "guerra" de escritas com o firmware ou com o tuned, e o usuário vê quem
  está sobrescrevendo.

### ADR-008 — Telemetria

- **Decisão:**
  - **Coleta:** 1 Hz para um ring buffer de 3600 amostras.
  - **Banco:** SQLite em WAL (`synchronous=NORMAL`, `auto_vacuum=INCREMENTAL`, migrações via
    `user_version`).
  - **Esquema:** `metrics(id, key, unit)` mais tabelas estreitas `WITHOUT ROWID` com chave
    `(metric_id, ts)`: `samples_raw` (valor), `samples_1m` e `samples_1h` (`avg`, `min`, `max`,
    `count`).
  - **Escrita:** em lote a cada 10 s. Uma escrita que falha mantém a fila para o próximo flush;
    a fila tem limite de 10 minutos, e acima disso as amostras não salvas mais antigas são
    descartadas.
  - **Rollups:** idempotentes, com watermark em `rollup_state`; a média é ponderada pela contagem.
    Os buckets são recalculados a partir da origem e substituídos. Uma amostra mais antiga que o
    watermark faz ele retroceder, assim como um relógio que voltou no tempo, e o dado atrasado é
    reagregado. A manutenção sempre faz o flush antes do rollup.
  - **Retenção:** 24 h / 30 d / 365 d, e 365 d para os eventos. Amostras brutas e minutos nunca
    são apagados antes de passarem pelo rollup.
  - **Estados discretos** (perfil, fonte de energia, experimentos, watchdog, overrides externos):
    tabela `events`, gravada na hora, sem lote.
  - **Consultas:** raw, 1m, 5m, 15m (agregados de `samples_1m`) e 1h, com limite de pontos.
    Passar do limite é um erro que pede uma granularidade mais grossa, nunca um truncamento
    silencioso. O bucket que contém o início do intervalo vem inteiro.
  - **Arquivo:** criado com modo 0600; os arquivos `-wal` e `-shm` herdam esse modo.
- **Consequências:** 36,9 MB medidos em regime permanente com 8 métricas (24 h brutas, 30 d de
  minutos, 365 d de horas), desgaste de SSD desprezível, e métricas dinâmicas (número variável de
  ventoinhas) sem mudar o esquema. Um flush de 10 segundos (80 valores) leva cerca de 0,1 ms, e o
  rollup incremental por minuto e o prune cerca de 0,2 ms cada.

### ADR-009 — API D-Bus tipada

- **Decisão:**
  - DTOs com `zvariant::Type` no `ufo-core` (feature `dbus`), compartilhados por daemon, CLI e
    GUI.
  - Nenhuma string recebida vira comando; toda entrada é convertida em newtypes e validada pela
    política antes de chegar ao ator.
  - Operações mutáveis têm rate limit e fila de profundidade limitada.
- **Consequências:** a classe de falha do AWCC (injeção de comando como root) não existe por
  construção.

### ADR-010 — Perfis e boot seguro

- **Decisão:**
  - Perfis built-in (os perfis de firmware) mais perfis do usuário em `/var/lib/ufo/profiles/`.
  - Estados `Draft → Confirmed → BootValidated`. `Confirmed` exige ter sobrevivido a um
    experimento confirmado; `BootValidated` é uma marcação explícita do usuário.
  - No startup, só um perfil `BootValidated` pode ser restaurado, a menos que o usuário tenha
    ligado "lembrar meu modo" (ADR-016).
  - Reiniciar o daemon não é um boot: o hardware continua com os ajustes. O último modo leva o
    `boot_id` em que foi escolhido, e dentro desse boot o ufod sempre o reassume, para que a
    reconciliação e o watchdog o protejam. Se não puder, porque o perfil foi editado ou é recusado,
    voltam os valores do firmware.
  - Antes de restaurar no boot, o daemon grava uma sentinela com o `boot_id` e a remove depois de
    alguns minutos estáveis. Se encontrar sentinela de um boot anterior, não restaura e registra o
    evento.
  - Ao trocar de configuração, os knobs que a anterior mudava e a nova não define voltam ao
    baseline do firmware (capturado antes da primeira escrita do ufo no boot), em melhor
    esforço.
  - Parar o daemon em ordem remove a sentinela: reiniciar o computador logo depois de um boot não
    é uma falha.
  - Depois de um boot que morreu antes de a sentinela ser removida, o último modo é esquecido,
    para que os boots seguintes também não o tentem.
- **Consequências:** um perfil instável nunca entra em loop de boot.

### ADR-011 — Experimentos resistentes a falhas

- **Decisão:**
  - O snapshot é gravado de forma atômica (arquivo temporário + `fsync` + `rename`) antes de
    aplicar, junto com o `boot_id`.
  - Timeout padrão de 30 s; sem confirmação, rollback.
  - Daemon reiniciado no mesmo boot: rollback. Novo boot: descarta o snapshot (o firmware já
    voltou ao padrão) e registra.
  - `PrepareForSleep(true)` do logind com experimento ativo: rollback antes de suspender, com um
    delay inhibitor mantendo a máquina acordada. Após o resume, os perfis confirmados são
    reaplicados. Parar o daemon também faz rollback.
  - Restaurar valores que o próprio ufo mudou (rollback, watchdog, suspensão, parada,
    recuperação de crash) é sempre permitido; o modo observe-only só recusa mudanças novas.
  - Um rollback que não consegue restaurar todos os knobs mantém o snapshot para recuperação, e
    novos experimentos são recusados até um `RestoreFirmwareDefaults` bem-sucedido.
- **Consequências:** nenhum valor experimental sobrevive a crash, reinício ou suspensão sem
  confirmação explícita.

### ADR-012 — Watchdog térmico

- **Decisão:**
  - Limiares configuráveis: CPU ≥ 95 °C ou GPU ≥ 86 °C sustentados por 10 s.
  - Só atua com experimento ativo ou perfil customizado aplicado. Com perfis de firmware, quem
    protege é o próprio firmware.
  - Ao disparar: aborta o experimento, aplica `balanced` com os limites de firmware, emite
    `WatchdogTripped`, registra em log e telemetria e entra em cooldown.
  - A recuperação exige ficar abaixo de `limiar − histerese`.
  - Sensores ausentes durante um experimento contam como condição de aborto.
- **Consequências:** liberdade para experimentar, com uma rede de proteção testável.

### ADR-013 — Tecla G com filtro no kernel

- **Decisão:**
  - O udev mapeia o scancode da tecla G (104 no teclado AT) para `KEY_PERFORMANCE`. O systemd 258
    e os mais novos já trazem essa regra para todo Dell e Alienware; os pacotes a levam para as
    versões antigas.
  - O daemon abre só o teclado interno, encontrado pelo barramento e por ter essa tecla, e aplica
    `EVIOCSMASK` duas vezes: uma máscara deixa passar eventos de tecla e descarta scancodes, a
    outra deixa passar `KEY_PERFORMANCE` e descarta as demais teclas. Depois esvazia a fila, e
    assim nada digitado entre abrir e filtrar o dispositivo é lido. Sem o filtro, o dispositivo é
    fechado.
  - Um toque alterna o G-Mode sem consultar o polkit: quem aperta está diante da máquina. Debounce
    de 300 ms, e toques durante a troca são descartados.
  - Ligado por padrão, como no AWCC. `SetGKey` desliga, e então o teclado nem fica aberto.
- **Consequências:** paridade com o AWCC sem transformar um daemon root num keylogger em
  potencial. A unit libera só esse teclado, somente leitura. As chamadas `ioctl` no `ufo-hal` e o
  registro do descritor no `ufo-daemon` são o único código `unsafe` do daemon.

### ADR-014 — GUI em Tauri v2

- **Decisão:**
  - React/TS (Vite) com uPlot. O backend Rust do app usa `zbus` no barramento de sistema e
    repassa eventos ao frontend.
  - Sem plugins `shell`/`fs`; CSP estrita; recusa rodar como root.
  - No início do `main`, se detectar NVIDIA + Wayland e o usuário não tiver definido a variável,
    define `WEBKIT_DISABLE_DMABUF_RENDERER=1` (contorna a tela branca do WebKitGTK).
  - O AppImage contém só a GUI e, sem daemon instalado, mostra diagnóstico e um assistente via
    PackageKit (D-Bus/polkit, sem subprocesso): o usuário escolhe o `.rpm`/`.deb` do ufo baixado
    num diálogo de arquivo (`dialog:allow-open`) e o PackageKit o instala depois
    da autenticação no polkit.
  - O lado Rust só faz a ponte: uma conexão com o barramento, disponibilidade do daemon via
    `NameOwnerChanged`, sinais repassados como eventos do Tauri e erros devolvidos com o tipo de
    erro do daemon. Os proxies D-Bus são compartilhados com a CLI (`ufo-core`, feature
    `dbus-client`).
  - Os tipos TypeScript são gerados a partir dos tipos Rust com `ts-rs` (feature `ts` do
    `ufo-core`); um teste falha quando `apps/gui/src/bindings.ts` está desatualizado.
  - Builds de release ativam a feature `custom-protocol` para embutir o frontend; sem frontend
    compilado, o `build.rs` gera uma página provisória para o portão do cargo não depender do npm.
  - Fora do Tauri, um backend de demonstração, claramente sinalizado, fornece dados sintéticos
    para o trabalho no frontend.
- **Consequências:** UI e gráficos ricos, ao custo de mais RAM e da dependência de WebKitGTK.

### ADR-015 — Controle ao vivo e o envelope de fábrica

- **Contexto:** o AWCC muda a velocidade das ventoinhas na hora, e o usuário espera o mesmo para
  ventoinhas e limites de potência sem salvar um perfil. A invariante 4 pede um timer de
  confirmação para mudanças experimentais.
- **Decisão:**
  - `SetManual(spec)` substitui os ajustes manuais pelo conjunto completo de knobs que o chamador
    quer. Um spec vazio devolve todos os knobs ao firmware.
  - Um spec *dentro do envelope de fábrica* é aplicado na hora, como um perfil confirmado. O
    envelope guarda o que o próprio firmware programa: o teto de CPU aprendido (ou a linha de base
    do boot), o limite de potência padrão da GPU informado pelo driver e o estado do turbo no
    boot. Estar dentro significa PL1/PL2 e watts da GPU iguais ou abaixo desses valores, turbo
    desligado ou como estava; o reforço das ventoinhas (somado à curva do EC) e os locked clocks
    (um teto) sempre se qualificam. Um knob cujo valor de fábrica é desconhecido nunca se
    qualifica.
  - O que passa do envelope (só possível quando um administrador define
    `allow_above_factory = true`, ou para um limite de GPU acima do padrão) roda como experimento
    com o timer de sempre e também exige a ação polkit `experiment`.
  - Um novo pedido substitui um experimento ad hoc em andamento revertendo-o antes, para que um
    snapshot nunca misture dois pedidos. Testar um perfil salvo bloqueia ajustes manuais até o
    teste acabar.
  - Ajustes manuais armam o watchdog térmico como qualquer ajuste customizado, são reconciliados
    como um perfil e só são restaurados no boot com "lembrar meu modo" (ADR-016).
- **Consequências:** os sliders da interface e o `ufoctl set` funcionam sem senha e sem contagem
  regressiva no caso comum, enquanto mudanças que poderiam esquentar a máquina além do
  comportamento de fábrica mantêm o dead-man's switch.

### ADR-016 — Lembrar meu modo

- **Contexto:** o usuário espera que o modo escolhido sobreviva a um reinício. Marcar cada perfil
  para o boot passava despercebido e não cobria o controle ao vivo. Só restaurar também não
  basta: o tuned aplica o perfil dele cerca de um segundo depois que o ufod inicia, e o KDE aplica
  no login o modo de energia das suas configurações, e a política `follow` (ADR-007) aceitava os
  dois.
- **Decisão:**
  - Uma chave, desligada por padrão, alterada com `SetRememberMode` sob `manage-profiles`.
    Ligá-la é a marcação explícita que a invariante 4 pede, dada uma vez para tudo o que o
    usuário mantiver.
  - O ufod registra o último modo a cada escolha do usuário: um perfil pelo nome, ou os próprios
    ajustes manuais. Mudanças feitas por outros programas, inclusive o controle de energia do
    ambiente gráfico, continuam sendo seguidas, mas não são registradas.
  - Com a chave ligada, perfis confirmados e ajustes manuais são restaurados como perfis
    validados para boot: revalidados, aplicados em transação, protegidos pela sentinela e pelo
    watchdog térmico. Rascunhos e experimentos não confirmados nunca são. Um disparo do watchdog,
    um boot que falhou e a volta aos valores do firmware apagam o registro.
  - Por 60 s depois da restauração, e de novo a cada login gráfico (`SessionNew` do logind, classe
    `user`, tipo `wayland` ou `x11`), um perfil de plataforma trocado por outro programa é
    devolvido em vez de seguido, com o backoff e o limite de contenção de sempre. Escolher
    qualquer coisa no ufo encerra essa janela.
  - A chave tem métodos próprios em vez de um campo em `State`, cujo formato é posicional, para
    que uma interface mais antiga continue funcionando com um daemon mais novo.
- **Consequências:** o modo sobrevive a reinícios e a atualizações do pacote. Mexer no controle de
  energia do ambiente no primeiro minuto após o login não tem efeito duradouro enquanto um modo
  restaurado está protegido. Se o driver NVIDIA não estiver carregado quando o ufod inicia, um
  modo com ajustes de GPU é recusado naquele boot e guardado para o próximo.

### ADR-017 — As estimativas de rotação são medidas

- **Contexto:** um reforço em porcentagem diz pouco sobre a rotação resultante. A fórmula da
  documentação do kernel é linear até 255, mas o G15 5530 chega à rotação máxima em 100.
- **Decisão:**
  - O ufod registra a rotação em que cada ventoinha estabiliza por boost, só no perfil `custom` e
    depois de 30 s sem mudança, suavizada no tempo e gravada quando varia 100 RPM.
  - Pontos medidos antes para um modelo preenchem as lacunas até o ufod ter os seus. São dados,
    consultados pelo nome da máquina, e qualquer medida próxima os substitui.
  - `GetFanEstimates` devolve uma rotação a cada 5 % de boost, interpolada e nunca decrescente;
    `None` abaixo do menor boost conhecido. As estimativas informam o usuário e nunca comandam o
    controle.
- **Consequências:** os sliders mostram mínimo, máximo e a rotação esperada, e avisam quando mais
  reforço não muda nada. Em um modelo não medido, elas aparecem depois dos primeiros minutos de
  uso. No automático a ventoinha segue a curva dela (ADR-019), então nenhuma rotação é estimada.

### ADR-018 — Ícone na bandeja e fechamento da janela

- **Contexto:** o usuário quer o aplicativo à mão sem uma janela. O GNOME não mostra ícones de
  bandeja sem uma extensão, e um aplicativo escondido sem ícone ficaria inacessível.
- **Decisão:**
  - O ícone usa o StatusNotifierItem por D-Bus (backend `linux-ksni` do Tauri), então os pacotes
    não precisam da libappindicator.
  - Fechar a janela a destrói em vez de escondê-la, o que libera a memória da webview; o ícone ou
    uma segunda abertura a recria. O `tauri-plugin-single-instance` mantém um só processo.
  - O ufo verifica nesse momento se há um host de bandeja. Sem ele, ou com a preferência
    desligada, fechar a janela encerra o aplicativo.
  - O menu aplica perfis com a mesma chamada `ApplyProfile` da janela, sob as mesmas regras do
    polkit. A webview envia os textos traduzidos.
  - Sem janela aberta, disparos do watchdog e trocas que falharam viram notificações.
- **Consequências:** o ufod nunca depende do aplicativo, então encerrá-lo não muda nada no
  hardware. Depois de atualizar o pacote, uma cópia na bandeja segue na versão antiga até sair.

### ADR-019 — Curvas de ventoinha em software

- **Contexto:** só dá para reforçar uma ventoinha no perfil `custom`, e nele o G15 5530 mantém a
  ventoinha sem reforço em cerca de 2300 RPM qualquer que seja a temperatura, ao menos entre 39 e
  54 °C (E2). O "automático", portanto, só era automático nos perfis do firmware.
- **Decisão:**
  - Enquanto o ufo mantém `custom`, toda ventoinha sem reforço próprio segue uma curva: reforço
    conforme a temperatura da CPU, da GPU ou da mais quente das duas. A curva pertence à ventoinha,
    não ao perfil, então os ajustes dos perfis e os tipos D-Bus ficam como estavam.
  - Uma curva tem de 2 a 8 pontos, com temperaturas crescentes e reforço que nunca cai. Toda
    ventoinha tem uma padrão, escolhida pelo que o rótulo diz que ela resfria.
  - A cada amostra: a leitura é suavizada, um reforço maior entra em no máximo 2 s, e um menor só
    3 °C depois, 10 pontos a cada 10 s. Passos de 5 % mantêm raras as escritas no firmware.
  - Guardrails acima da curva: reforço máximo a 5 °C de um limite do watchdog, em qualquer dos
    chips, e quando o sensor some. O watchdog continua armado, já que `custom` é um ajuste próprio.
  - Uma curva só soma à rotação que a ventoinha teria sem ela, então alterá-la pede a ação `tune`,
    como o controle ao vivo dentro dos valores de fábrica.
  - Se o ufod termina, ninguém segue a curva. Enquanto mantém `custom`, ele guarda
    `fan-hold.json`, e o `ExecStopPost` roda `ufod --release-fans`, que volta ao perfil do firmware
    daquele boot, a menos que outro programa tenha trocado o perfil. Ao reiniciar, o ufod reassume
    o modo (ADR-010).
- **Consequências:** as ventoinhas reagem ao calor em todos os modos do ufo, inclusive depois de
  uma queda do daemon. As curvas padrão vêm das medidas de um modelo; nos outros são um palpite
  cuidadoso que o usuário pode redesenhar.

### ADR-020 — Um reforço em porcentagem é do que a ventoinha consegue fazer

- **Contexto:** a interface do kernel recebe um reforço de 0 a 255, e o ufo o mostrava como 0 a
  100%. O G15 5530 já chega à rotação máxima por volta de 100, então os 60% de cima de todo slider e
  de toda curva não mudavam nada, e a parte útil ficava grosseira.
- **Decisão:**
  - Cada ventoinha tem uma escala: 0% é nenhum reforço, 100% o menor reforço bruto a partir do qual
    a ventoinha fica a 2% da maior rotação conhecida, arredondado para cima em múltiplos de 5 para
    não mudar a cada medida. Ela vem das medidas e dos pontos de referência da ADR-017; uma
    ventoinha sem nenhum dado fica com 255.
  - Ajustes, perfis e `SetManual` continuam em reforço bruto, então um perfil quer dizer o mesmo
    depois de atualizar. Um reforço bruto acima de 100% aparece como 100%.
  - As curvas de ventoinha ficam em porcentagem da escala. O arquivo da 0.6.0, em porcentagem de
    255, é convertido uma vez e arredondado para cima, para nenhuma ventoinha ficar mais lenta; o
    `cooling-curves.json` agora leva `version: 2`.
  - Os guardrails das curvas (perto de um limite do watchdog, sensor perdido) continuam gravando
    255: uma escala errada não pode enfraquecê-los.
  - `GetFanScales` devolve a escala e a rotação a cada 5% dela. `GetFanEstimates` continua, na
    escala antiga de 0 a 255, para interfaces anteriores à 0.7.0.
  - Abaixo de 0% o firmware só oferece parar a ventoinha (o `pwm` 0 do `dell_smm`), que o ufo não
    escreve.
- **Consequências:** os sliders andam de 1 em 1%, cerca de 27 RPM no G15 5530, por toda a faixa que
  importa. A escala ainda pode andar um passo enquanto o ufod aprende uma máquina nova.

## 3. Contrato D-Bus (rascunho v1)

- **Nome:** `io.github.lucastelso.Ufo1`
- **Objeto:** `/io/github/lucastelso/Ufo1`

### `io.github.lucastelso.Ufo1.Manager`

| Membro | Tipo | Autorização |
|---|---|---|
| `GetState() → State` | método | livre |
| `GetCapabilities() → Capabilities` | método | livre |
| `GetLimits() → Limits` | método | livre |
| `GetFanEstimates() → a(y, aau)` | método | livre; em 0–255, para clientes anteriores à 0.7.0 |
| `GetFanScales() → a(yyaau)` | método | livre: ventoinha, reforço bruto em 100%, RPM a cada 5% |
| `GetFanCurves() → a(ysa(yy)b)` | método | livre: ventoinha, sensor, pontos (°C, %), padrão |
| `SetFanCurve(fan: y, sensor: s, points: a(yy))` | método | `…ufo.tune`; sem pontos volta a padrão |
| `ListProfiles() → a(Profile)` | método | livre |
| `ApplyProfile(name: s)` | método | `…ufo.apply-profile` |
| `ToggleGMode()` | método | `…ufo.apply-profile` |
| `RestoreFirmwareDefaults()` | método | `…ufo.apply-profile` |
| `SetManual(spec: ProfileSpec, timeout_s: u) → (mode: s, id: s)` | método | `…ufo.tune`, mais `…ufo.experiment` além dos valores de fábrica |
| `StartExperiment(spec: ProfileSpec, timeout_s: u) → id: s` | método | `…ufo.experiment` |
| `TryProfile(name: s, timeout_s: u) → id: s` | método | `…ufo.experiment` |
| `ConfirmExperiment(id: s)` | método | quem iniciou o experimento ou `…ufo.experiment` |
| `RevertExperiment(id: s)` | método | livre (reverter é sempre seguro) |
| `SaveProfile(name: s, spec: ProfileSpec)` / `DeleteProfile(name: s)` | método | `…ufo.manage-profiles` |
| `SetBootValidated(name: s, value: b)` | método | `…ufo.manage-profiles` |
| `GetRememberMode() → b` | método | livre |
| `SetRememberMode(value: b)` | método | `…ufo.manage-profiles` |
| `GetGKey() → (bbs)` | método | aberto: ligada, disponível, problema |
| `SetGKey(value: b)` | método | `…ufo.manage-profiles` |
| `StateChanged(State)` | sinal | — |
| `ExperimentStarted(id: s, deadline_ms: x)` / `ExperimentEnded(id: s, outcome: s, reason: s)` | sinal | — |
| `WatchdogTripped(sensor: s, temp_mc: i, sustained_s: u)` | sinal | — |
| `ExternalOverride(knob: s, expected: s, observed: s, agent: s)` | sinal | — |

- `timeout_s = 0` usa o padrão da política. `ExperimentEnded.outcome` é `confirmed` ou
  `rolled_back`, com o motivo (`timeout`, `user_revert`, `watchdog`, `suspend`, `shutdown`, …).
  `WatchdogTripped.temp_mc` vale -1 quando um sensor parou de responder.
- Um perfil em rascunho não pode ser aplicado: o `TryProfile` o executa como experimento, e
  confirmá-lo marca o perfil como `Confirmed`. Perfis de firmware built-in sempre se aplicam
  direto.
- `Limits` traz as faixas efetivas (faixa de PL1 e máximo de PL2 da CPU, faixa de potência da
  GPU, piso e máximo de clock, boost mínimo das ventoinhas, timeouts de experimento) ou o motivo
  de os limites da CPU estarem indisponíveis.
- A autorização é verificada antes de pegar a trava de controle, porque o polkit pode esperar uma
  senha enquanto o watchdog continua rodando.

### `io.github.lucastelso.Ufo1.Telemetry`

| Membro | Tipo |
|---|---|
| `Sample(ts_ms: x, values: a(sd), profile: s, power_source: s)` | sinal a 1 Hz |
| `Recent(seconds: u) → a(Sample)` | método (ring buffer) |
| `Query(metrics: as, from: x, to: x, granularity: s) → a(Series)` | método |
| `Events(since: x, limit: u) → a(Event)` | método |
| `ListMetrics() → a(Metric)` | método |

Chaves de métrica: `cpu.temp`, `gpu.temp`, `cpu.power`, `gpu.power`, `fan.<id>.rpm` e
`fan.<id>.pct`. Granularidades: `raw`, `1m`, `5m`, `15m` e `1h`.

### Erros

`io.github.lucastelso.Ufo1.Error.`{`NotAuthorized`, `SafetyViolation`, `Unsupported`,
`ObserveOnly`, `Busy`, `NotFound`, `Hardware`, `Contended`, `InvalidArgs`, `Internal`}.
`SafetyViolation` traz a faixa efetiva permitida. `InvalidArgs` cobre entrada malformada
(granularidade desconhecida, chave de métrica inválida, intervalo invertido, pontos demais);
`Internal` cobre falhas do lado do daemon, como o banco de telemetria.

### Codificação no barramento

Os DTOs ficam no `ufo-core` (feature `dbus`, módulo `ufo_core::dbus`). Valores físicos trafegam
como números simples em unidades fixas (W, °C, MHz, RPM, %), timestamps como milissegundos Unix
(`x`) e `Option<T>` como array de zero ou um elemento (`a…`). O `State` tem só estado de mudança
lenta (perfil, fonte de energia, turbo, limites RAPL por interface e efetivo, boosts das
ventoinhas, limites da GPU, motivos do observe-only e serviços concorrentes); as leituras
rápidas vão no `Sample`. O `StateChanged` só é emitido quando o `State` difere do último
publicado.

### Polkit

| Ação | `allow_any` | `allow_inactive` | `allow_active` |
|---|---|---|---|
| `io.github.lucastelso.ufo.apply-profile` | `auth_admin` | `auth_admin` | `yes` |
| `io.github.lucastelso.ufo.tune` | `auth_admin` | `auth_admin` | `yes` |
| `io.github.lucastelso.ufo.experiment` | `auth_admin` | `auth_admin` | `auth_admin_keep` |
| `io.github.lucastelso.ufo.manage-profiles` | `auth_admin` | `auth_admin` | `auth_admin_keep` |

O `allow_active=yes` em `apply-profile` permite trocar perfis já confirmados sem senha, o que
viabiliza a integração com o gamemode; o `allow_active=yes` em `tune` faz o mesmo para ajustes ao
vivo dentro dos valores de fábrica (ADR-015). Administradores locais podem ajustar via
`/etc/polkit-1/rules.d`.

## 4. `safety.toml` (rascunho)

Os valores finais e a validação são definidos nas Fases 2 e 8. Os tetos abaixo são limites
externos genéricos: com `allow_above_factory = false`, o teto aprendido do firmware prevalece.

```toml
[cpu]
pl1_min_w = 15.0            # abaixo disso o sistema pode travar por throttling extremo
pl1_max_w = 120.0
pl2_max_w = 160.0
allow_above_factory = false

[gpu]
power_min_w = 35.0          # a NVML reporta piso de 1 W, sem uso prático
power_max_w = 120.0
clock_floor_mhz = 600       # menor clock máximo aceito em locked clocks

[watchdog]
cpu_critical_c = 95
gpu_critical_c = 86
sustain_s = 10
hysteresis_c = 3
cooldown_s = 60

[experiment]
default_timeout_s = 30
max_timeout_s = 300

[reconcile]
interval_s = 5
max_reverts = 3
window_s = 300
platform_profile = "follow" # follow | reassert
```

Se o arquivo existir mas for inválido, o daemon **falha fechado**: fica em observe-only e
reporta o erro.

## 5. Modelo de ameaças

**Ativos:** integridade térmica do hardware; estabilidade do sistema; privacidade do usuário
(entrada de teclado); integridade do processo root; dados de telemetria (baixa sensibilidade).

**Atores:** processo malicioso na sessão do usuário; outros usuários locais; conteúdo hostil na
webview da GUI; arquivos de perfil ou estado corrompidos. Não há superfície de rede: o daemon só
escuta o barramento de sistema.

**Fronteiras de confiança:** barramento D-Bus (usuário → root); sysfs e drivers (kernel);
`libnvidia-ml` (FFI fechada rodando como root); `/etc/ufo` e `/var/lib/ufo`, ambos só do root.

| # | Ameaça | Mitigação |
|---|---|---|
| T1 | Injeção de comando como root (a classe do AWCC) | sem shell nem subprocesso; API tipada; newtypes |
| T2 | Valores fora da faixa danificam o hardware ou travam o sistema | interseção hardware ∩ `safety.toml` ∩ firmware; rejeição explícita; watchdog; experimentos com rollback; boot seguro |
| T3 | Controle não autorizado (outros usuários, apps em segundo plano) | polkit por ação; sem senha só para perfis confirmados na sessão ativa |
| T4 | Negação de serviço por excesso de requisições | rate limit, ator single-flight, filas limitadas, limite de pontos nas consultas |
| T5 | Keylogging pelo recurso da tecla G | `EVIOCSMASK` no kernel; recurso desligável; nada de entrada registrado em log |
| T6 | Arquivos de perfil ou estado adulterados | diretório de estado 0700 root; parse validado; falha fechada |
| T7 | XSS ou comprometimento da webview | GUI sem privilégios, sem plugins `shell`/`fs`, CSP estrita; o daemon revalida tudo |
| T8 | Cadeia de suprimentos | `Cargo.lock` e `package-lock.json` versionados; dependências mínimas; auditoria de licenças |
| T9 | Raio de dano de um daemon comprometido (inclusive via FFI da NVML) | `ProtectSystem=strict`, `ReadWritePaths` mínimos, `PrivateNetwork`, `DevicePolicy=closed`, `CapabilityBoundingSet` e `SystemCallFilter` mínimos, `NoNewPrivileges` |
| T10 | Oscilação por disputa com firmware ou outros agentes | backoff e estado `Contended` (ADR-007) |
| T11 | Path traversal via nomes do sysfs | caminhos construídos só a partir de entradas descobertas sob `sysfs_root`; nomes validados |
| T12 | Experimento sobrevivendo a reboot ou suspend | `boot_id` no snapshot e rollback em `PrepareForSleep` (ADR-011) |

**Riscos residuais:** regras polkit afrouxadas pelo administrador; bugs de firmware ou EC; a
biblioteca NVML é código fechado executado como root (mitigado pelo sandbox).

## 6. Observabilidade

`tracing` com `tracing-journald` quando o stderr é o journal (o dispositivo e o inode do
`JOURNAL_STREAM` batem com o stderr; a variável sozinha é herdada por processos filhos) e
`tracing-subscriber` (fmt) nos demais casos. As mensagens trazem os detalhes no próprio texto,
porque o `journalctl` mostra só a mensagem por padrão. O nível vem de `UFOD_LOG` (sintaxe do
`EnvFilter`). O watchdog do systemd só é alimentado enquanto as amostras continuam chegando, então
uma thread de hardware travada faz o daemon ser reiniciado. Eventos relevantes (perfis, experimentos,
watchdog, overrides externos, fonte de energia) também vão para a tabela `events` da
telemetria, consultável pela CLI e pela GUI.
