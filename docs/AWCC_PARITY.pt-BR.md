# Paridade funcional com o AWCC 1.15.0

[English](AWCC_PARITY.md) | **Português (Brasil)**

Referência: [tr1xem/AWCC](https://github.com/tr1xem/AWCC), tag `v1.15.0` (commit `e2393eb`), a
mesma versão instalada na máquina de desenvolvimento (`/usr/bin/awcc` + `awccd.service`).

**Clean-room:** este documento registra apenas fatos (interfaces, códigos e comportamentos
observáveis). Nenhum código do AWCC é copiado ou adaptado. O clone local fica em `AWCC/`, fora
do controle de versão.

## 1. Como o AWCC 1.15.0 funciona

- **Identificação do modelo:** lê `/sys/class/dmi/id/product_name` e procura a entrada em
  `/etc/awcc/database.json`, que traz três bitmaps (`featureSet`, `thermalModes` e
  `lightingModes`). Entrada do G15 5530: `featureSet=1111111`, `thermalModes=11001111`,
  `lightingModes=111111`.
- **Controle térmico:** sempre pelo método ACPI `\_SB.<prefixo>.WMAX` via o módulo
  `acpi_call`. O prefixo é `AMWW` em Intel, `AMW3` em AMD e `AMW1` em alguns modelos. A chamada
  vira a string de shell `pkexec sh -c 'echo "…" > /proc/acpi/call && cat /proc/acpi/call'`.
- **Operações WMAX usadas:**
  - `0x14` (Thermal_Information): `0x0B` lê o modo atual; `0x0C` lê o boost da ventoinha
    (`0x32` = CPU, `0x33` = GPU).
  - `0x15` (Thermal_Control): `0x01` define o código do modo; `0x02` define o boost.
  - `0x25` (Game_Shift_Status): flag enviada antes de entrar ou sair do G-Mode.
- **Turbo Boost:** `echo [01] | sudo tee /sys/devices/system/cpu/intel_pstate/no_turbo` (ou
  `cpufreq/boost` em AMD), encaminhado ao daemon.
- **Daemon `awccd`:** roda como root e escuta um socket Unix com dono UID 1000 (fixo no código).
  Executa via `popen` as strings recebidas que passam numa allowlist de regex. Também lê o
  teclado interno por evdev: `MSC_SCAN` 104 alterna o G-Mode e 105 cicla o brilho RGB.
- **Iluminação:** transferências de controle libusb (relatórios de 33 bytes) para os
  dispositivos USB `187c:0550`/`0551` (protocolo AW-ELC).
- **`test-modes`:** grava no EC cada código de 0xA0 a 0xAB para descobrir os modos suportados.
- **GUI:** Dear ImGui (GLFW/OpenGL).

## 2. Mapeamento recurso a recurso

| Recurso AWCC | Comando | Mecanismo no AWCC | Equivalente no ufo | Fase |
|---|---|---|---|---|
| Consultar modo | `qm` | WMAX 0x14/0x0B | leitura do perfil `alienware-wmi`; `ufoctl status` / `GetState` | 3, 6, 7 |
| Quiet | `q` | 0x15/0x01, 0xA3 | perfil `quiet` | 3, 6, 7 |
| Balanced | `b` | 0xA0 | perfil `balanced` | 3, 6, 7 |
| Performance | `p` | 0xA1 | perfil `balanced-performance` | 3, 6, 7 |
| Battery Saver | `bs` | 0xA5 | perfil `low-power` | 3, 6, 7 |
| Cool | `c` | 0xA2 | perfil `cool` (não existe no G15 5530) | 3, 6, 7 |
| Full Speed | `fs` | 0xA4 | perfil `performance` em modelos sem G-Mode | 3, 6, 7 |
| Manual | `m` | 0x00 | perfil `custom` | 3, 6, 7 |
| G-Mode | `g` | 0x25 + 0x15/0x01, 0xAB | perfil `performance` (o driver liga o G-Mode) | 3, 6, 7 |
| Alternar G-Mode | `gt` | consulta + definição | `ToggleGMode`: alterna entre `performance` e o perfil anterior; `ufoctl gmode toggle` | 6, 7 |
| Ler boost | `cb`, `gb` | 0x14/0x0C | leitura de `fanN_boost` no hwmon `alienware_wmi` | 3, 7 |
| Definir boost | `scb N`, `sgb N` | 0x15/0x02 | escrita de `fanN_boost` (valor bruto 0–255) dentro de perfil ou experimento | 3, 6, 7 |
| Turbo Boost | `st`, `getturbo` | `sudo tee no_turbo` | escrita direta pelo daemon, como knob do perfil (`--turbo`) | 2, 3, 6, 7 |
| Tecla G | (daemon) | evdev, `MSC_SCAN` 104 | evdev filtrado no kernel (hwdb + `EVIOCSMASK`) | 11a |
| Tecla de luz / brilho | (daemon) | evdev 105 + libusb | **fora do escopo** | — |
| Efeitos RGB (`static`, `breathe`, `wave`, `bkf`, `spectrum`, `rainbow`, `defaultblue`, `lb*`) | vários | libusb AW-ELC | **fora do escopo** | — |
| Informações do dispositivo | `device-info` | `database.json` | capabilities descobertas dinamicamente; `ufoctl caps` | 7 |
| Teste de modos | `test-modes` | varre códigos no EC | substituído pela leitura de `choices` do kernel, sem escrita | 3 |
| Teste de zonas | `test-zones` | libusb | **fora do escopo** | — |
| Daemon sem sudo | `-d` | socket + `popen` | `ufod`: API D-Bus tipada + polkit + systemd endurecido | 6, 8 |
| GUI | `-g` | ImGui | Tauri v2 + React/TS + uPlot | 9 |
| Integração com gamemode | `awcc g` / `awcc b` no `gamemode.ini` | CLI | `ufoctl profile apply performance` / `balanced` sem senha (polkit `allow_active`) | 7, 8 |

Observação sobre o boost: o AWCC rotula o valor como "%" (0–100), mas a ABI do kernel aceita
0–255 bruto. O experimento E2 (`HARDWARE_DISCOVERY.pt-BR.md`) confirma como o EC interpreta valores
acima de 100.

## 3. O que o ufo adiciona ao baseline

- Limites de potência da CPU (Intel RAPL PL1/PL2), com read-after-write, reconciliação e
  detecção de interfaces travadas pelo firmware.
- Power limit da GPU via NVML, com fallback para locked clocks.
- `safety.toml`: a faixa permitida é a interseção dos limites do hardware com os da política.
- Modo experimento com dead-man's switch (rollback automático em 30 s).
- Watchdog térmico, boot seguro (só perfis validados para boot) e sentinela de boot.
- Telemetria em séries temporais (1 Hz, rollups por minuto e por hora, retenção).
- Detecção de agentes concorrentes (`thermald`, `tuned-ppd`, `nvidia-powerd`, `awccd`).
- Curva de ventoinha em software (Fase 11b, condicionada ao experimento E2).

## 4. Fora do escopo do v1

| Item | Motivo |
|---|---|
| Iluminação (RGB AW-ELC e backlight) | Decisão de 2026-12-06. O G15 5530 de teste não tem controlador RGB, e o KDE já controla o backlight via UPower. |
| Varredura de modos no EC (`test-modes`) | Escreve códigos arbitrários no EC; o kernel já informa os perfis suportados. |
| `database.json` e prefixos ACPI por modelo | Substituídos pela descoberta via drivers do kernel. |
| `acpi_call` | Removido por design (ADR-001 em `ARCHITECTURE.pt-BR.md`). |

## 5. Diferença de modelo de segurança

No AWCC 1.15.0 o daemon root executa strings de shell recebidas pelo socket. A allowlist usa
regex com `.*` no trecho do prefixo ACPI, e isso permite injetar comandos arbitrários executados
como root por qualquer processo do UID 1000. O ufo elimina essa classe de falha por construção:

- nenhuma string vira comando;
- a API D-Bus é tipada e toda entrada é validada por newtypes no `ufo-core`;
- a autorização passa pelo polkit;
- o daemon roda num sandbox systemd.

Detalhes no modelo de ameaças, em `ARCHITECTURE.pt-BR.md`.

## 6. Nota sobre o clone local

O clone em `AWCC/` está no HEAD (`v1.19.0`+17). Entre `v1.15.0` e o HEAD, o histórico traz
principalmente novos modelos em `database.json`, correções de prefixo ACPI e correções no daemon
(permissões, double free, limpeza do socket), sem recursos térmicos novos. A referência de
paridade continua sendo `v1.15.0`.
