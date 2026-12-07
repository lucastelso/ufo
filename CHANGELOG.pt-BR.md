# Changelog

[English](CHANGELOG.md) | **Português (Brasil)**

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
- Documentação bilíngue: inglês por padrão, com versão em português (pt-BR) ao lado de cada
  documento.
