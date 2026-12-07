# ufo

[English](README.md) | **Português (Brasil)**

Suíte em Rust para controle térmico, gerenciamento de ventoinhas, limitação de potência
(CPU via Intel RAPL e GPU via NVIDIA NVML) e telemetria em séries temporais para notebooks
Dell G-Series / Alienware no Linux.

> **Status:** pré-alfa, em desenvolvimento. Ainda não há nada pronto para uso.

## Princípios

- **Separação de privilégios:** só o daemon `ufod` (systemd) escreve no hardware. A CLI
  (`ufoctl`) e a GUI rodam como usuário comum e falam com o daemon por D-Bus de sistema,
  com autorização via polkit.
- **Sem shell nem subprocessos de controle:** leitura e escrita diretas em `sysfs` e FFI da
  NVML. Nada de `acpi_call`, `nvidia-smi` ou `sh -c`.
- **Guardrails:** limites validados (`safety.toml` ∩ limites do hardware), experimentos com
  rollback automático, watchdog térmico e boot seguro (só perfis validados são restaurados).
- **Baixo overhead:** coleta a 1 Hz, SQLite em modo WAL com rollups e retenção automáticos.

## Estrutura

| Caminho | Conteúdo |
|---|---|
| `crates/core` | Domínio puro: newtypes validados, política de segurança, portas da HAL, máquinas de estado |
| `crates/hal` | Adaptadores de hardware: sysfs, NVML e HAL simulada para testes |
| `crates/telemetry` | Ring buffer, armazenamento SQLite, rollups e retenção |
| `crates/daemon` | `ufod`: serviço privilegiado (D-Bus, watchdog, reconciliação) |
| `crates/cli` | `ufoctl`: cliente de linha de comando |
| `docs/` | Descoberta de hardware, paridade com o AWCC e arquitetura |

## Desenvolvimento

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
