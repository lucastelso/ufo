<p align="center">
  <img src="packaging/icons/ufo.svg" width="128" height="128" alt="Ícone do ufo">
</p>

<h1 align="center">ufo</h1>

<p align="center">
  <strong>Controle térmico, de ventoinhas e de potência para notebooks Dell G-Series e Alienware no Linux.</strong><br>
  Um daemon seguro, uma ferramenta de linha de comando e um aplicativo de desktop, escritos em Rust.
</p>

<p align="center">
  <img alt="Plataforma: Linux" src="https://img.shields.io/badge/plataforma-Linux-2b6cb0">
  <img alt="Rust 1.100, edição 2024" src="https://img.shields.io/badge/rust-1.100%20%C2%B7%202024-b7410e">
  <img alt="Pacotes: rpm, deb, AppImage" src="https://img.shields.io/badge/pacotes-rpm%20%C2%B7%20deb%20%C2%B7%20AppImage-4a5568">
  <img alt="Licença: GPL-3.0-or-later" src="https://img.shields.io/badge/licen%C3%A7a-GPL--3.0--or--later-2f855a">
  <img alt="Situação: pré-alfa" src="https://img.shields.io/badge/situa%C3%A7%C3%A3o-pr%C3%A9--alfa-c05621">
</p>

<p align="center"><a href="README.md">English</a> | <strong>Português (Brasil)</strong></p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/dashboard-pt-BR-dark.png">
  <img alt="O painel do ufo: mostradores de temperatura, potência e ventoinhas, o cartão de controle ao vivo com sliders de ventoinha, CPU e GPU, e o gráfico de temperatura com os limites do watchdog térmico" src="docs/images/dashboard-pt-BR-light.png">
</picture>

<p align="center"><sub>O painel, com dados de demonstração.</sub></p>

> **Situação: pré-alfa.** Os pacotes são gerados e instalados no Fedora, no Debian e no Ubuntu,
> e perfis, reforço das ventoinhas, limites da CPU e a volta do modo no boot estão em uso num Dell
> G15 5530 real. A tecla G e as curvas de ventoinha só rodaram contra hardware simulado até agora;
> os passos de validação no hardware real estão em [docs/INSTALL.pt-BR.md](docs/INSTALL.pt-BR.md), seção 6.

## O que ele faz

- **Controle ao vivo, como no AWCC.** Sliders para o reforço de cada ventoinha, a potência
  sustentada (PL1) e de pico (PL2) da CPU, o limite de potência e de clock da GPU NVIDIA e o
  Turbo Boost. Mais ventoinha ou menos watts só esfriam a máquina, então essas mudanças valem
  no instante em que você solta o slider. Cada slider de ventoinha mostra a rotação esperada,
  medida na sua própria máquina.
- **Curvas de ventoinha.** Arraste os pontos da curva de cada ventoinha, pela temperatura da CPU ou
  da GPU. As que você não reforçou seguem a curva enquanto o ufo está no controle, e o firmware
  reassume se o ufod parar.
- **Perfis.** Os modos do próprio firmware (silencioso, equilibrado, desempenho…) e as suas
  combinações. Um perfil seu é testado com contagem regressiva antes de poder ser aplicado.
- **Lembra do seu modo.** Ligue **Lembrar meu modo ao reiniciar** e o último perfil ou ajuste
  manual que você manteve volta junto com o computador, mesmo quando o ambiente gráfico aplica o
  próprio modo de energia no login.
- **Proteções.** Cada pedido é conferido contra o hardware, os valores do próprio firmware e a
  política do administrador (`/etc/ufo/safety.toml`). Mudanças além dos valores de fábrica se
  desfazem sozinhas se você não as mantiver, e um watchdog térmico descarta ajustes
  personalizados se a CPU ou a GPU ficar no limite.
- **Telemetria.** Temperaturas, potência e rotação das ventoinhas a cada segundo, guardadas por
  um ano de forma agregada, com gráficos dos últimos cinco minutos até a última semana.
- **Convive com o desktop.** O controle de modo de energia do KDE e do GNOME continua
  funcionando; o ufo percebe outros programas que mudam os mesmos ajustes (thermald, tuned, o
  próprio firmware) e avisa, em vez de brigar com eles.
- **Fica na bandeja.** Fechar a janela deixa um ícone que troca de modo. No GNOME isso exige a
  extensão AppIndicator; veja o [INSTALL](docs/INSTALL.pt-BR.md#ícone-na-bandeja).
- **Explica a si mesmo.** Cada conceito do aplicativo tem um **?** com uma explicação simples, e
  a interface fala português do Brasil e inglês.

| Perfis | Serviços e diagnóstico |
|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/profiles-pt-BR-dark.png"><img alt="Página de perfis: perfis do firmware, o fluxo de testar e manter e o formulário de novo perfil" src="docs/images/profiles-pt-BR-light.png"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/diagnostics-pt-BR-dark.png"><img alt="Página de diagnóstico: estado do daemon e os serviços que mexem no mesmo hardware, com o que cada um faz" src="docs/images/diagnostics-pt-BR-light.png"></picture> |

## Instalação

Baixe o pacote do seu sistema na
[página de releases](https://github.com/lucastelso/ufo/releases):

| Sistema | Pacote | Conteúdo |
|---|---|---|
| Fedora 40 em diante | `ufo-<versão>-1.x86_64.rpm` | daemon, `ufoctl`, aplicativo de desktop |
| Debian 13, Ubuntu 24.04 em diante | `ufo_<versão>-1_amd64.deb` | daemon, `ufoctl`, aplicativo de desktop |
| Qualquer distribuição recente | `ufo_<versão>_amd64.AppImage` | só o aplicativo; precisa do daemon de um pacote |

```sh
sudo dnf install ./ufo-*.x86_64.rpm      # Fedora
sudo apt install ./ufo_*_amd64.deb       # Debian, Ubuntu
```

O daemon inicia sozinho e o **ufo** aparece entre os seus aplicativos. Se você usa o AWCC,
desligue-o antes; o [docs/INSTALL.pt-BR.md](docs/INSTALL.pt-BR.md) mostra como fazer isso, como
voltar atrás e como conferir que tudo funciona.

## Hardware suportado

O ufo é desenvolvido e testado num **Dell G15 5530** (Intel Core i7-13650HX, NVIDIA GeForce RTX
3050 Laptop) com Fedora 45. Ele descobre o que a máquina oferece em tempo de execução em vez de
supor um modelo, então outros notebooks Dell G-Series e Alienware cujo firmware é exposto pelo
driver `alienware-wmi` do kernel devem funcionar; os limites de CPU precisam do Intel RAPL e o
controle da GPU precisa do driver NVIDIA. O `ufoctl caps` e o `ufoctl doctor` dizem o que a sua
máquina suporta.

## Como funciona

```mermaid
flowchart LR
    gui["Aplicativo de desktop<br>(seu usuário)"] -- D-Bus --> ufod
    cli["ufoctl<br>(seu usuário)"] -- D-Bus --> ufod
    ufod["ufod<br>serviço do sistema"] -- polkit --> auth["Isto é permitido?"]
    ufod -- sysfs --> fw["Perfis e ventoinhas do firmware<br>limites Intel RAPL"]
    ufod -- NVML --> gpu["GPU NVIDIA"]
    ufod --> db[("SQLite<br>telemetria")]
```

- **Só o daemon mexe no hardware.** O aplicativo e o `ufoctl` rodam como seu usuário e pedem ao
  `ufod` via D-Bus; o polkit decide quem pode mudar o quê.
- **Sem shell, sem programas auxiliares.** O ufo lê e escreve direto nas interfaces do kernel e
  fala com o driver NVIDIA pela biblioteca dele; nunca roda `acpi_call`, `nvidia-smi` ou `sh -c`.
- **Nada experimental no boot.** Seus ajustes só voltam quando o computador liga se você pedir, e
  nunca depois de um boot que não terminou. Rascunhos, ajustes não confirmados e modos que
  superaqueceram ficam de fora.

O projeto, as decisões e o contrato D-Bus estão em
[docs/ARCHITECTURE.pt-BR.md](docs/ARCHITECTURE.pt-BR.md).

## Linha de comando

O `ufoctl` roda como seu usuário; o ufod consulta o polkit quando uma mudança exige autorização.

```sh
ufoctl status                        # ajustes, leituras e por que mudanças podem ser recusadas
ufoctl caps                          # hardware e as faixas que um pedido precisa respeitar
ufoctl doctor                        # problemas comuns: AWCC, tuned, módulos faltando…
ufoctl gmode toggle                  # ou aperte a tecla G
ufoctl set --fan 1=50% --fan 2=50%   # ao vivo, como no AWCC: aplica na hora
ufoctl set --pl1 35 --pl2 45         # soma limites de CPU às ventoinhas
ufoctl curve set 1 60=0% 75=50% 85=100%  # o que a ventoinha 1 faz no automático; 100% é a rotação máxima
ufoctl set --auto                    # tudo de volta ao firmware
ufoctl experiment start --pl1 35 --pl2 45 --timeout 60   # volta atrás se você não confirmar
ufoctl profile save frio --pl1 35 --pl2 45
ufoctl profile try frio              # confirmar marca o perfil como confirmado
ufoctl profile boot-validate frio    # restaurar no boot
ufoctl remember on                   # ou: sempre trazer de volta o último modo
ufoctl telemetry tail
ufoctl telemetry query cpu.temp gpu.temp --since 6h --granularity 15m
ufoctl events --since 2h
```

Todo comando aceita `--json`.

## Documentação

| Documento | O que cobre |
|---|---|
| [INSTALL](docs/INSTALL.pt-BR.md) | Instalação, migração do AWCC, como voltar atrás, validação no hardware |
| [ARCHITECTURE](docs/ARCHITECTURE.pt-BR.md) | Decisões de projeto (ADRs), contrato D-Bus, política de segurança, modelo de ameaças |
| [HARDWARE_DISCOVERY](docs/HARDWARE_DISCOVERY.pt-BR.md) | O que o Dell G15 5530 expõe ao Linux, e o roteiro de experimentos |
| [AWCC_PARITY](docs/AWCC_PARITY.pt-BR.md) | Como cada recurso do AWCC corresponde ao ufo |
| [CHANGELOG](CHANGELOG.pt-BR.md) | Mudanças de cada versão |

## Desenvolvimento

| Caminho | Conteúdo |
|---|---|
| `crates/core` | Domínio puro: unidades validadas, política de segurança, portas de hardware, máquinas de estado |
| `crates/hal` | Adaptadores de hardware: sysfs, NVML e uma máquina simulada para testes |
| `crates/telemetry` | Ring buffer, armazenamento SQLite, rollups e retenção |
| `crates/daemon` | `ufod`: serviço privilegiado (D-Bus, watchdog, reconciliação) |
| `crates/cli` | `ufoctl`: cliente de linha de comando |
| `apps/gui` | `ufo-gui`: aplicativo de desktop (Tauri v2, React/TypeScript, uPlot) |
| `packaging/` | unit do systemd, política do polkit e do D-Bus, política de segurança padrão, ícones, script de build |
| `docs/` | Instalação, arquitetura, descoberta de hardware e paridade com o AWCC |

Para rodar o daemon sem root, somente leitura, no barramento de sessão:

```sh
cargo run -p ufo-daemon -- --bus session --observe-only --state-dir /tmp/ufo-state
cargo run -p ufo-cli -- --session status
```

O aplicativo de desktop contra esse daemon, com recarga automática:

```sh
cd apps/gui && npm ci
UFO_GUI_SESSION=1 npm run tauri dev
```

Só `npm run dev` serve a interface no navegador com dados de demonstração sinalizados.

Para gerar o `.rpm`, o `.deb` e o AppImage em `target/packages/` (precisa de `cargo-deb` e
`cargo-generate-rpm`):

```sh
packaging/build.sh
```

Portão de qualidade obrigatório antes de cada commit:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

A documentação é escrita em inglês, com uma versão em português (pt-BR) mantida ao lado de
cada arquivo, com o sufixo `.pt-BR.md`.

## Licença

GPL-3.0-or-later. Consulte [LICENSE](LICENSE).

Este projeto não é afiliado, endossado nem patrocinado pela Dell. O
[tr1xem/AWCC](https://github.com/tr1xem/AWCC) serve apenas como referência de paridade
funcional; todo o código aqui é original.
