# CLAUDE.md — Diretrizes de Engenharia, Arquitetura e Segurança

## 1. Propósito do Projeto

Este projeto é uma suíte moderna, segura e de baixo overhead em **Rust** para controle térmico, gerenciamento de ventoinhas, limitação ativa de potência (CPU e GPU) e telemetria em séries temporais para notebooks Dell G-Series / Alienware no Linux.

### Motivação e Referência Funcional
- **Baseline de referência:** [tr1xem/AWCC](https://github.com/tr1xem/AWCC), especificamente a versão **`1.15.0-Stable`** atualmente em uso na máquina de desenvolvimento, mas que não está mai disponível nos releases. Fiz o git clone do código atual, que está em `/AWCC`
- **Objetivo:** Superar o baseline unificando em uma arquitetura limpa e segura:
  1. Controle de perfis térmicos e ventoinhas expostos pelo kernel Linux (`alienware-wmi`, `platform_profile`, `dell-smm-hwmon`, etc.).
  2. Controle ativo de potência em **Watts** para **CPU (Intel RAPL)** e **GPU (NVIDIA NVML)**, com foco em reduzir temperaturas sob carga, diminuir desgaste térmico e prolongar a vida útil do hardware.
  3. Liberdade controlada para o usuário experimentar e testar configurações sem risco de danificar a máquina ou travar o sistema operacional.
  4. Dashboard de telemetria em **séries temporais** (RPM e % das ventoinhas, Watts da CPU e GPU, temperaturas) com janelas e agregações ajustáveis (tempo real, média por minuto e por hora).
- **Regra de implementação limpa (Clean-Room):** O repositório `tr1xem/AWCC` (`1.15.0-Stable`) serve como referência de paridade funcional, caminhos de kernel e comportamentos conhecidos do hardware. Todo código neste projeto deve ser escrito originalmente em Rust, respeitando licenças de terceiros.

---

## 2. Contexto de Desenvolvimento e Hardware-Alvo

O desenvolvimento e os testes reais ocorrem primariamente na seguinte estação de trabalho:
- **Notebook:** Dell G15 5530
- **CPU:** Intel Core i7-13650HX (13ª geração, Raptor Lake-HX)
- **GPU:** Híbrida — NVIDIA GeForce RTX 3050 6GB Laptop + Intel Raptor Lake-S UHD Graphics
- **RAM:** 32 GB DDR5
- **SO Principal:** Fedora Linux com KDE Plasma (sessão **Wayland**)
- **Alvo de Distribuição:** Empacotamento nativo em **`.rpm`** (Fedora/RHEL), **`.deb`** (Debian/Ubuntu) e estratégia desacoplada para **`.AppImage`**.

> Embora o Dell G15 5530 seja a máquina primária de validação, a camada de abstração de hardware (`hal`) deve descobrir capacidades dinamicamente para não acoplar o código a índices fixos de um único boot ou modelo.

---

## 3. Arquitetura Obrigatória (Cargo Workspace)

Adotar Arquitetura Hexagonal / DDD leve em um **Cargo Workspace**:

```text
.
├── CLAUDE.md
├── CHANGELOG.md
├── Cargo.toml
├── docs/
│   ├── HARDWARE_DISCOVERY.md   # Inventário real coletado na Fase 0
│   ├── AWCC_PARITY.md          # Mapeamento do tr1xem/AWCC v1.15.0-Stable
│   └── ARCHITECTURE.md         # ADRs, contrato D-Bus, modelo de ameaças
├── crates/
│   ├── core/                   # Domínio puro, Newtypes validados, traits (HAL), perfis, regras de safety
│   ├── hal/                    # sysfs (hwmon, powercap, platform_profile), nvml-wrapper e MockHAL
│   ├── telemetry/              # SQLite em modo WAL, ring buffer, rollups (raw/1m/1h), retenção
│   ├── daemon/                 # Serviço privilegiado (tokio, zbus D-Bus, watchdog, reconciliação)
│   └── cli/                    # Cliente CLI fino para controle, diagnóstico e automação
├── apps/
│   └── gui/                    # Interface gráfica sem privilégios (comunica-se apenas via D-Bus)
└── packaging/
    ├── systemd/                # Unit hardened do daemon
    ├── polkit/                 # Políticas .policy e configuração D-Bus
    ├── rpm/                    # Configuração cargo-generate-rpm / spec
    ├── deb/                    # Configuração cargo-deb e maintainer scripts
    └── appimage/               # Empacotamento da GUI portátil (desacoplada do daemon)
```

---

## 4. Invariantes de Segurança (NÃO NEGOCIÁVEIS)

1. **Separação Estrita de Privilégios:**
   - A **GUI** e a **CLI** NUNCA executam como `root`. Rodar GUI como root expõe escalonamento de privilégio e quebra integração no Wayland (temas, clipboard, permissões).
   - Toda escrita em `sysfs` ou chamadas privilegiadas da NVML ocorre exclusivamente no **daemon `systemd`**, exposto via **D-Bus de sistema (`zbus`)** e protegido por **Polkit**.
2. **Zero Shell Injection e Zero Subprocessos de Controle:**
   - É estritamente proibido invocar `sh -c`, `bash`, `nvidia-smi`, `echo > /sys/...` ou comandos externos via `std::process::Command` para ler sensores ou aplicar configurações de hardware.
   - Utilizar exclusivamente leitura/escrita direta validada em `sysfs` e FFI via `nvml-wrapper` (`libnvidia-ml.so`).
3. **Validação no Daemon (Zero Trust na UI):**
   - Toda entrada recebida via D-Bus deve ser validada no crate `core` através de Newtypes (`Watts`, `Celsius`, `Rpm`, `Percent`, `ClockMhz`).
   - Respeitar a interseção mais restritiva entre os limites reportados pelo hardware e o arquivo de proteção `/etc/<app-name>/safety.toml` (ex: impedir `PL1 < 15W` para evitar travamento do sistema; exigir `PL2 >= PL1`).
4. **Liberdade com Guardrails (Modo Experimento e Watchdog):**
   - **Dead-man's switch:** Alterações experimentais suportam timer de rollback automático (padrão 30s) caso o usuário não confirme a estabilidade.
   - **Watchdog térmico:** Se um perfil customizado causar temperatura sustentada acima dos limiares críticos configuráveis (ex: CPU >= 95°C ou GPU >= 86°C por 10s), o daemon aborta o experimento, reverte para `balanced` e registra o evento no log/telemetria.
   - **Segurança de boot:** Perfis experimentais NUNCA são aplicados automaticamente na inicialização do sistema; apenas perfis marcados explicitamente como "Validados para Boot" podem ser restaurados pelo daemon no startup. A chave "Lembrar meu modo ao reiniciar", desligada por padrão e ligada pelo próprio usuário, equivale a essa marcação explícita para perfis confirmados e ajustes manuais mantidos (ADR-016); rascunhos e experimentos não confirmados continuam fora.
5. **Hardening do `systemd`:**
   - A unit do daemon deve aplicar sandboxing máximo compatível com acesso a `sysfs`, D-Bus e `/dev/nvidia*` (`ProtectHome=yes`, `PrivateTmp=yes`, `NoNewPrivileges=yes`, `ProtectSystem=strict` com `ReadWritePaths` mínimos).

---

## 5. Ressalvas Conhecidas de Hardware, Kernel e Empacotamento

Estas armadilhas devem ser tratadas desde o design inicial — não como correções tardias:

- **Índices voláteis de `hwmon`:** Os caminhos `/sys/class/hwmon/hwmonX` mudam de número entre boots. **Nunca fazer hardcode de `hwmonX`.** O `hal` deve descobrir sensores dinamicamente lendo `/sys/class/hwmon/hwmon*/name`.
- **Sobrescrita silenciosa do Intel RAPL:** Alterar `constraint_0_power_limit_uw` (PL1) e `constraint_1_power_limit_uw` (PL2) em `/sys/class/powercap/intel-rapl*` pode ser revertido silenciosamente pelo Embedded Controller (EC) da Dell, pelo `thermald` ou ao conectar/desconectar o carregador AC.
  - *Mitigação obrigatória:* Implementar verificação *read-after-write*, monitoramento de eventos de energia (AC/bateria) e um **loop de reconciliação** no daemon que detecta desvios, reaplica o perfil quando apropriado e sinaliza na UI caso o firmware esteja travando o valor.
- **Limitações de NVML em GPUs NVIDIA Mobile (RTX 3050 Laptop):** Com `nvidia-powerd` (Dynamic Boost) ativo ou restrições de VBIOS, `set_power_management_limit` pode retornar `NotSupported` ou oferecer margem mínima.
  - *Mitigação obrigatória:* Consultar dinamicamente `[min, max]` via `get_power_management_limit_constraints` e implementar **GPU Locked Clocks** (`set_gpu_locked_clocks`) como mecanismo complementar/fallback para controlar consumo (W) e temperatura de forma determinística.
- **Stack de GUI no Wayland + NVIDIA:**
  - Caso a GUI utilize **Tauri v2** (React/TS + ECharts/uPlot), prever explicitamente o bug conhecido de tela branca/flickering do WebKitGTK sob Wayland + NVIDIA (tratando fallback seguro de `WEBKIT_DISABLE_DMABUF_RENDERER=1` quando necessário).
  - Caso utilize **Rust nativo (`egui` + `egui_plot` ou `iced`)**, garantir renderização limpa via Vulkan/Wayland e baixo consumo de memória em segundo plano.
- **Realidade do Empacotamento (`.rpm`, `.deb` vs `AppImage`):**
  - `.rpm` e `.deb` entregam a stack completa (`daemon` + `cli` + `gui` + unit `systemd` + política `polkit`).
  - `AppImage` é autocontido e **não instala serviços `systemd` nem políticas Polkit nativamente**. O target AppImage deve empacotar apenas o cliente GUI portátil, exibindo diagnóstico claro (e instrução/assistente via `pkexec`) caso o daemon de sistema ainda não esteja instalado.

---

## 6. Arquitetura de Telemetria (Séries Temporais)

- **Baixíssimo overhead:** O daemon coleta métricas a 1 Hz em memória (ring buffer para streaming em tempo real via sinais D-Bus) e persiste em **SQLite embarcado em modo WAL** (sem SGBD externo).
- **Métricas mínimas:** Fan RPM (e % quando disponível), CPU Power (W), GPU Power (W), CPU Temp (°C), GPU Temp (°C), Perfil Térmico Ativo, Fonte de Energia (AC/Bateria).
- **Rollups automáticos e retenção (evitar crescimento infinito do banco):**
  1. `samples_raw`: resolução de 1s — retenção de 24 horas.
  2. `samples_1m`: `avg`, `min`, `max` por minuto — retenção de 30 dias.
  3. `samples_1h`: `avg`, `min`, `max` por hora — retenção de 1 ano.
- A camada de consulta deve suportar janelas e granularidades ajustáveis pela UI (tempo real, 1 min, 5 min, 15 min, 1 hora).

---

## 7. Padrões de Código, Testes e Versionamento

### Rust
- **Proibido `.unwrap()` e `.expect()` em código de produção** (permitido apenas em `#[cfg(test)]`).
- **Tratamento de erros:** `thiserror` nas crates de biblioteca (`core`, `hal`, `telemetry`); `anyhow` nos binários (`daemon`, `cli`).
- **Observabilidade:** `tracing` + `tracing-subscriber` com suporte a `journald` no daemon.
- **Comentários:** Apenas em invariantes críticos, peculiaridades do EC/kernel ou decisões arquiteturais não óbvias. Sem comentários óbvios ou narrativos.
- **Portão de qualidade obrigatório antes de todo commit:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace`

### Testabilidade sem Hardware Real
- Toda implementação de `sysfs` no `hal` deve aceitar um `sysfs_root: PathBuf` injetável.
- Os testes unitários e de integração devem montar árvores `sysfs` simuladas com `tempfile`, espelhando a estrutura real do Dell G15 5530 coletada na Fase 0.
- Cobertura obrigatória de testes para: invariantes de segurança (`Watts`, `PL2 >= PL1`), disparo e recuperação do watchdog térmico, rollback do modo experimento e cálculos de rollup/retenção do SQLite.

### Documentação
- Toda documentação do projeto (`README`, `CHANGELOG`, `docs/` e demais arquivos Markdown destinados a usuários e contribuidores) é escrita em **inglês por padrão**, com uma **versão em português (pt-BR)** mantida em paralelo.
- **Convenção de arquivos:** a versão em inglês usa o nome canônico (`README.md`, `docs/ARCHITECTURE.md`); a versão em português fica ao lado, com o sufixo `.pt-BR.md` (`README.pt-BR.md`, `docs/ARCHITECTURE.pt-BR.md`).
- As duas versões têm o mesmo conteúdo, são atualizadas no mesmo commit e trazem no topo um link para a outra língua.
- **Fora do escopo desta regra:** este `CLAUDE.md`, mantido apenas em português, e a documentação dentro do código (comentários e doc comments do Rust), mantida apenas em inglês.

### Git e Releases
- **Branching:** `main` sempre verde e estável; desenvolver em branches semânticas por fase/feature (`feat/hal-rapl`, `feat/daemon-dbus`, `fix/nvml-fallback`, `chore/rpm-packaging`).
- **Commits:** **Conventional Commits** estritos (`feat(hal): ...`, `fix(daemon): ...`, `refactor(core): ...`, `docs: ...`, `test(telemetry): ...`), atômicos e frequentes.
- **Versionamento:** SemVer iniciando em `0.1.0`, mantendo `CHANGELOG.md` no formato *Keep a Changelog*.