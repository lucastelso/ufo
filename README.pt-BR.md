# ufo

[English](README.md) | **Português (Brasil)**

Suíte em Rust para controle térmico, gerenciamento de ventoinhas, limitação de potência
(CPU via Intel RAPL e GPU via NVIDIA NVML) e telemetria em séries temporais para notebooks
Dell G-Series / Alienware no Linux.

> **Status:** pré-alfa. Os pacotes são gerados e instalam, mas o controle do hardware só foi
> exercitado contra uma máquina simulada; a validação no hardware real está pendente
> ([docs/INSTALL.pt-BR.md](docs/INSTALL.pt-BR.md), seção 6).

## Princípios

- **Separação de privilégios:** só o daemon `ufod` (systemd) escreve no hardware. A CLI
  (`ufoctl`) e a GUI rodam como usuário comum e falam com o daemon por D-Bus de sistema,
  com autorização via polkit.
- **Sem shell nem subprocessos de controle:** leitura e escrita diretas em `sysfs` e FFI da
  NVML. Nada de `acpi_call`, `nvidia-smi` ou `sh -c`.
- **Guardrails:** limites validados (`safety.toml` ∩ limites do hardware), experimentos com
  rollback automático, watchdog térmico e boot seguro (só perfis validados são restaurados).
- **Controle ao vivo:** sliders de ventoinha e potência, como no AWCC, que são aplicados na hora
  enquanto ficam dentro dos valores de fábrica; passar deles pede que você mantenha a mudança
  (ADR-015).
- **Baixo overhead:** coleta a 1 Hz, SQLite em modo WAL com rollups e retenção automáticos.

## Estrutura

| Caminho | Conteúdo |
|---|---|
| `crates/core` | Domínio puro: newtypes validados, política de segurança, portas da HAL, máquinas de estado |
| `crates/hal` | Adaptadores de hardware: sysfs, NVML e HAL simulada para testes |
| `crates/telemetry` | Ring buffer, armazenamento SQLite, rollups e retenção |
| `crates/daemon` | `ufod`: serviço privilegiado (D-Bus, watchdog, reconciliação) |
| `crates/cli` | `ufoctl`: cliente de linha de comando |
| `apps/gui` | `ufo-gui`: interface gráfica (Tauri v2, React/TypeScript, uPlot) |
| `packaging/` | unit do systemd, política do polkit e do D-Bus, política de segurança padrão, ícones |
| `docs/` | Descoberta de hardware, paridade com o AWCC e arquitetura |

## Uso

Instalação, migração do AWCC e validação no hardware:
[docs/INSTALL.pt-BR.md](docs/INSTALL.pt-BR.md).

O `ufoctl` roda como seu usuário; o ufod consulta o polkit quando uma mudança exige autorização.

```sh
ufoctl status                      # configurações, leituras e por que mudanças podem ser recusadas
ufoctl caps                        # hardware e as faixas que um pedido precisa respeitar
ufoctl doctor                      # problemas comuns: AWCC, tuned, módulos faltando…
ufoctl gmode toggle
ufoctl set --fan 1=50% --fan 2=50%   # ao vivo, como no AWCC: aplica na hora
ufoctl set --pl1 35 --pl2 45         # soma limites de CPU às ventoinhas
ufoctl set --auto                    # tudo de volta ao firmware
ufoctl experiment start --pl1 35 --pl2 45 --timeout 60   # volta atrás se você não confirmar
ufoctl profile save frio --pl1 35 --pl2 45
ufoctl profile try frio            # confirmar marca o perfil como confirmado
ufoctl profile boot-validate frio  # restaurar no boot
ufoctl telemetry tail
ufoctl telemetry query cpu.temp gpu.temp --since 6h --granularity 15m
ufoctl events --since 2h
```

Todo comando aceita `--json`.

## Desenvolvimento

Para rodar o daemon sem root, somente leitura, no barramento de sessão:

```sh
cargo run -p ufo-daemon -- --bus session --observe-only --state-dir /tmp/ufo-state
cargo run -p ufo-cli -- --session status
```

A interface gráfica contra esse daemon, com recarga automática:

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
