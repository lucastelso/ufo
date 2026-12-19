# Changelog

[English](CHANGELOG.md) | **Português (Brasil)**

Todas as mudanças relevantes deste projeto são documentadas neste arquivo.

O formato segue o [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/) e o projeto
adere ao [Versionamento Semântico](https://semver.org/lang/pt-BR/).

## [Unreleased]

## [0.7.0] - 2026-12-19

### Alterado

- **100% de reforço agora é a rotação máxima.** Antes era o 255 do kernel, e o Dell G15 5530 já
  chega à rotação máxima por volta de 100, então a maior parte de cada slider de ventoinha não mudava
  nada. Agora cada ventoinha tem a própria escala, medida pelo ufod: 0% é a menor rotação que o
  firmware permite e 100% é a rotação máxima. Os sliders andam de 1 em 1%. Os perfis mantêm as
  rotações.
- As curvas de ventoinha da 0.6.0 são convertidas para a escala nova sem deixar nenhuma ventoinha
  mais lenta. As curvas padrão chegam à rotação máxima nas mesmas temperaturas de antes.
- Novo ícone: o disco voador mantém a ventoinha embaixo e ganha um domo de vidro com um alien
  pequeno no comando.

### Adicionado

- D-Bus: `GetFanScales`.

## [0.6.0] - 2026-12-13

### Adicionado

- **Curvas de ventoinha.** Enquanto o ufo controla as ventoinhas, as que não têm reforço próprio
  seguem uma curva da temperatura da CPU ou da GPU. Desenhe arrastando pontos no Controle ao vivo,
  ou com `ufoctl curve`. Perto do limite do watchdog elas sempre vão ao reforço máximo.
- Quando o ufod para ou cai enquanto controla as ventoinhas, elas voltam ao firmware.
- D-Bus: `GetFanCurves` e `SetFanCurve`.

### Alterado

- Os controles das ventoinhas dizem quem manda em 0: o firmware ou a curva.

### Corrigido

- Com reforço em só uma ventoinha, a outra ficava numa velocidade baixa e fixa, ao menos até 54 °C,
  embora o aplicativo a chamasse de automática. Agora ela segue a própria curva.
- Se outro programa tivesse deixado as ventoinhas em modo manual antes de o ufod iniciar, voltar aos
  valores do firmware voltava para isso. Agora volta para `balanced`.

## [0.5.0] - 2026-12-13

### Adicionado

- **A tecla G alterna o G-Mode.** Apertar de novo traz de volta os ajustes de antes. Uma chave em
  Perfis e `ufoctl gmode key on|off` controlam isso. O kernel esconde do ufod todas as outras
  teclas, então ele nunca vê o que você digita.
- O `ufoctl doctor` confere a tecla G.
- D-Bus: `GetGKey` e `SetGKey`.

### Corrigido

- Reiniciar o ufod, como faz a atualização do pacote, deixava ajustes manuais e perfis confirmados
  no hardware sem reconciliação nem watchdog térmico. Agora o ufod os reassume, ou volta aos
  valores do firmware se não puder.
- Sair do G-Mode ia para `balanced` quando havia ajustes manuais ativos antes; agora eles voltam.
- Depois que o controle de energia do desktop tirava o computador do G-Mode, ligar e desligar o
  G-Mode podia deixá-lo ligado.

## [0.4.0] - 2026-12-12

### Adicionado

- **Ícone na bandeja.** Fechar a janela mantém o ufo na bandeja, onde um menu troca entre os
  perfis do firmware e os confirmados. Uma chave na barra lateral desativa isso. O GNOME precisa da
  extensão AppIndicator; sem bandeja, fechar a janela encerra o aplicativo, e ele avisa.
- Notificações dos disparos do watchdog térmico com a janela fechada.

### Alterado

- Abrir o ufo duas vezes traz a janela existente para a frente.

## [0.3.0] - 2026-12-12

### Adicionado

- **Tema claro, escuro ou do sistema**, escolhido no rodapé da barra lateral.
- **Rotação estimada nos sliders de reforço:** o mínimo, o máximo, a rotação esperada e a diferença
  para a atual. O ufod mede enquanto você usa as ventoinhas. No G15 5530 elas chegam à rotação
  máxima por volta de +40 %, e o slider avisa.
- D-Bus: `GetFanEstimates`.

### Alterado

- Ícone novo: um disco voador inclinado cuja barriga é uma ventoinha.
- A barra lateral fica visível enquanto a página rola.

### Corrigido

- Voltar uma única ventoinha para Auto a deixava na rotação máxima, em vez de seguir a curva do
  firmware.
- O texto branco nos botões principais tinha pouco contraste.

## [0.2.0] - 2026-12-12

### Adicionado

- **Lembrar meu modo ao reiniciar**, uma chave no aplicativo e `ufoctl remember on|off`,
  desligada por padrão. O último perfil ou ajuste manual que você manteve volta quando o
  computador liga, e o ufod o protege enquanto o tuned e o ambiente gráfico aplicam o próprio modo
  de energia na inicialização e no login. Rascunhos, ajustes não confirmados e modos que
  superaqueceram ou travaram um boot nunca voltam.
- D-Bus: `GetRememberMode` e `SetRememberMode`.

### Alterado

- O menu de aplicativos descreve o ufo como controle térmico para notebooks Dell G-Series.

### Corrigido

- Reiniciar o computador menos de dois minutos depois de uma restauração contava como boot com
  falha, e o ufod esquecia o perfil. Uma parada em ordem não conta mais.

## [0.1.0] - 2026-12-09

### Adicionado

- Cargo workspace com as crates `ufo-core`, `ufo-hal`, `ufo-telemetry`, `ufo-daemon` (`ufod`)
  e `ufo-cli` (`ufoctl`).
- Toolchain fixada, lints do workspace (proibição de `unwrap`/`expect` fora de testes) e CI
  com o portão de qualidade.
- Documentação da Fase 0: inventário de hardware do Dell G15 5530 e roteiro de experimentos
  (`docs/HARDWARE_DISCOVERY.pt-BR.md`), paridade com o AWCC 1.15.0 (`docs/AWCC_PARITY.pt-BR.md`) e
  arquitetura com ADRs, contrato D-Bus e modelo de ameaças (`docs/ARCHITECTURE.pt-BR.md`).
- `ufo-core`: newtypes validados (`Watts`, `Celsius`, `Rpm`, `Percent`, `ClockMhz`,
  `FanBoost`), limites de CPU com a invariante `PL2 ≥ PL1`, limite efetivo entre RAPL MSR e
  MMIO, cálculo de potência por energia com wraparound, perfis térmicos do kernel, alvos de GPU
  com fallback para locked clocks e perfis com ciclo `Draft → Confirmed → BootValidated`.
- `ufo-core`: política de segurança (`safety.toml`) com padrões seguros, falha fechada e
  interseção entre hardware, política e teto do firmware.
- `ufo-core`: portas síncronas da HAL e máquinas de estado puras para watchdog térmico,
  experimentos com dead-man's switch, reconciliação com contenção e restauração no boot.
- `ufo-hal`: adaptadores sysfs sob uma raiz injetável, descobrindo dispositivos por nome (nunca
  por índices voláteis): seleção do handler de `platform-profile` (com preferência pelo
  `alienware-wmi`), ventoinhas com boost apenas via `alienware_wmi`, temperaturas da CPU e do EC,
  zonas RAPL MSR e MMIO com escrita ordenada de PL1/PL2 e read-back, toggle de turbo, detecção de
  AC e dispositivos de vídeo PCI com seu estado de energia em runtime.
- `ufo-hal`: descoberta que monta as portas `Hardware` do core e um relatório de diagnóstico,
  validada somente leitura no Dell G15 5530 real.
- `ufo-hal` (feature `test-support`): árvore sysfs simulada do Dell G15 5530 e um `MockHal` em
  memória com registro de escritas, falhas injetadas e escritas ignoradas.
- `ufo-hal` (feature `nvml`, ativa por padrão): adaptador da GPU NVIDIA que carrega
  `libnvidia-ml.so.1` em runtime, com leituras (potência, temperatura, clock gráfico, power limit
  configurado e enforced), capabilities e escritas (power limit, locked clocks, reset). Uma guarda
  checa o estado de energia em runtime do PCI antes de toda chamada ao driver, de modo que uma
  dGPU suspensa nunca é acordada, e abre a sessão NVML de forma preguiçosa. Validado somente
  leitura na RTX 3050 Laptop do G15 5530.
- `ufo-core`: leituras da GPU informam o power limit configurado ao lado do enforced, que
  divergem com o NVIDIA Dynamic Boost.
- `ufo-telemetry`: ring buffer de 1 hora para as visões ao vivo e um store SQLite (WAL,
  `synchronous=NORMAL`, auto-vacuum incremental, migrações versionadas, modo 0600) com métricas
  registradas no primeiro uso, escrita em lote e uma fila limitada que sobrevive a falhas do
  banco.
- `ufo-telemetry`: rollups idempotentes de 1 minuto e 1 hora com média ponderada pela contagem e
  watermarks que retrocedem com amostras atrasadas; retenção de 24 h / 30 d / 365 d que nunca
  apaga dados antes do rollup; consultas raw, 1m, 5m, 15m e 1h com limite de pontos; e um log de
  eventos para mudanças de estado discretas. Cerca de 37 MB em regime com 8 métricas.
- `ufo-core` (feature `dbus`): tipos de wire do D-Bus para estado, capabilities e telemetria.
- `ufod` (somente leitura, fase 6a): thread de ator de hardware, sampler de 1 Hz alimentando a
  telemetria e o sinal `Sample`, interfaces `Manager` (`GetState`, `GetCapabilities`,
  `StateChanged`) e `Telemetry` (`Recent`, `Query`, `Events`, `ListMetrics`) com erros tipados,
  eventos para mudanças observadas de perfil e fonte de energia, carga do `safety.toml` com
  falha fechada, detecção de serviços concorrentes via systemd (um `awccd` ativo força
  observe-only), log no journald e notificações de prontidão e watchdog para o systemd.
  `--bus session --observe-only` roda sem root.
- `ufod` (controle, fase 6b): perfis (perfis de firmware built-in e perfis do usuário com o ciclo
  `Draft → Confirmed → BootValidated`), transação ordenada de aplicação com rollback,
  experimentos com dead-man's switch persistido (prazo, revert, watchdog, suspensão, parada e
  recuperação de crash), watchdog térmico com retorno ao `balanced`, reconciliação de mudanças
  externas com detecção de contenção, teto de potência do firmware aprendido por versão de BIOS,
  restauração no boot protegida por sentinela, alternância de G-Mode, autorização polkit
  verificada antes da trava de controle e rate limit nas chamadas que alteram estado.
- `ufo-hal`: o relatório de descoberta inclui o modelo da máquina e a versão da BIOS.
- `ufoctl`: `status`, `caps`, `gmode toggle`, `events`, `restore-defaults`,
  `profile list|show|apply|save|try|delete|boot-validate`, `experiment start|confirm|revert`,
  `telemetry tail|query|metrics` e `doctor`, todos com `--json`. No terminal, os experimentos
  perguntam se as configurações devem ser mantidas antes do prazo. O `doctor` mostra o estado do
  daemon, os módulos do kernel, os handlers de platform profile, o piso de frequência da CPU
  imposto pelo tuned, a NVML e os serviços concorrentes. Recusa rodar como root.
- `ufo-gui`: interface gráfica em Tauri v2 com painel ao vivo (indicadores e gráficos de
  temperatura, potência e ventoinhas a partir das amostras ao vivo ou dos rollups de até 7 dias),
  perfis com aplicar, testar, restaurar no boot e apagar, formulário de ajustes limitado pelas
  faixas efetivas, contagem regressiva do experimento com manter e reverter, eventos e
  diagnóstico capaz de instalar o pacote do daemon via PackageKit a partir do AppImage. Recusa
  rodar como root e contorna a tela branca do WebKitGTK no Wayland com NVIDIA.
- `ufo-core`: proxies de cliente D-Bus compartilhados (feature `dbus-client`) e declarações
  TypeScript dos tipos de wire (feature `ts`).
- Pacotes: um `.rpm` (Fedora 40 ou mais novo) e um `.deb` (Debian 13 ou mais novo, Ubuntu 24.04
  ou mais novo) com o daemon, a CLI, a interface gráfica, a unit do systemd, as ações do polkit, a
  política do barramento e o arquivo de ativação, o `/etc/ufo/safety.toml` como arquivo de
  configuração, a entrada de menu e os ícones; os scripts habilitam o ufod na instalação, o
  reiniciam nas atualizações e o param, revertendo qualquer experimento, antes da remoção. Um
  AppImage traz só a interface. O `packaging/build.sh` gera os três. A instalação e a remoção
  foram testadas em contêineres Fedora 45, Debian 13 e Ubuntu 24.04.
- Empacotamento: `ufod.service` endurecido (exposição 1,3 no `systemd-analyze security`),
  ações do polkit, política do barramento de sistema, arquivo de ativação D-Bus e o
  `/etc/ufo/safety.toml` padrão, conferidos contra o código por testes; `docs/INSTALL.pt-BR.md`
  com instalação manual, migração do AWCC e os passos de validação no hardware.
- Documentação bilíngue: inglês por padrão, com versão em português (pt-BR) ao lado de cada
  documento.

- Controle ao vivo sem perfil (ADR-015): o método D-Bus `SetManual` e o `ufoctl set`
  (`--fan N=PORCENTO|auto`, `--pl1/--pl2`, `--gpu-power`, `--gpu-clocks`, `--turbo`, `--auto`).
  Ajustes dentro dos valores de fábrica são aplicados na hora; além deles, rodam como
  experimento. Nova ação polkit `io.github.lucastelso.ufo.tune`, liberada para a sessão ativa.
- `ActiveProfileDto` e `ExperimentDto` trazem seus ajustes, e o `LimitsDto` os limiares do
  watchdog térmico. Essas mudanças alteram as assinaturas D-Bus: atualize daemon, CLI e interface
  juntos.
- O `ufoctl` mostra o reforço das ventoinhas em porcentagem, além do valor bruto.
- Interface: controle ao vivo no painel (reforço das ventoinhas em porcentagem, PL1/PL2,
  potência e limite de clock da GPU, Turbo), aplicado ao soltar o slider; uma explicação (?) ao
  lado de cada conceito; inglês e português do Brasil, seguindo o locale do sistema, com troca
  na barra lateral; eixos de tempo com marcas espaçadas e redondas e a data numa segunda linha;
  linhas tracejadas do watchdog e do PL1 nos gráficos; mostradores com o limite atual, o modo
  das ventoinhas e um aviso perto do limite do watchdog; a tabela de serviços explica o que
  cada um faz e se importa.
- README com o ícone do aplicativo, capturas de tela nos modos claro e escuro, o hardware
  suportado e um diagrama de como as partes se encaixam.

### Corrigido

- Serviços não instalados (como o `power-profiles-daemon` no Fedora, que traz o `tuned-ppd` no
  lugar) apareciam como `inactive`; o ufod, o `ufoctl doctor` e a interface agora os mostram como
  não instalados. O `AgentDto` ganhou o campo `installed`.

[Unreleased]: https://github.com/lucastelso/ufo/compare/v0.7.0...HEAD
[0.7.0]: https://github.com/lucastelso/ufo/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/lucastelso/ufo/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/lucastelso/ufo/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/lucastelso/ufo/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/lucastelso/ufo/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/lucastelso/ufo/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/lucastelso/ufo/releases/tag/v0.1.0
