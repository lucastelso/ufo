# Changelog

Todas as mudanças relevantes deste projeto são documentadas neste arquivo.

O formato segue o [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/) e o projeto
adere ao [Versionamento Semântico](https://semver.org/lang/pt-BR/).

## [Unreleased]

### Adicionado

- Cargo workspace com as crates `ufo-core`, `ufo-hal`, `ufo-telemetry`, `ufo-daemon` (`ufod`)
  e `ufo-cli` (`ufoctl`).
- Toolchain fixada, lints do workspace (proibição de `unwrap`/`expect` fora de testes) e CI
  com o portão de qualidade.
- Documentação da Fase 0: inventário de hardware do Dell G15 5530 e roteiro de experimentos
  (`docs/HARDWARE_DISCOVERY.md`), paridade com o AWCC 1.15.0 (`docs/AWCC_PARITY.md`) e
  arquitetura com ADRs, contrato D-Bus e modelo de ameaças (`docs/ARCHITECTURE.md`).
