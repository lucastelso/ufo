# Descoberta de Hardware — Dell G15 5530

[English](HARDWARE_DISCOVERY.md) | **Português (Brasil)**

Inventário da máquina de desenvolvimento, base para a HAL (`ufo-hal`) e para as fixtures de
teste que simulam o `sysfs`.

- **Parte A** (seções 1–11): coleta somente leitura, feita em 2026-12-06 sem privilégios.
- **Parte B** (seção 12): roteiro da Fase 0b, com experimentos que escrevem no hardware. O
  usuário executa os comandos manualmente, com `sudo`, e anota os resultados aqui.

> Os comandos de shell deste documento são ferramentas manuais de descoberta. O código do
> ufo nunca invoca shell, `echo > /sys/...` nem `nvidia-smi` (CLAUDE.md §4.2).

Identificadores únicos (UUID da GPU, números de série) foram omitidos de propósito.

---

## Parte A — Inventário (somente leitura)

### 1. Identidade e plataforma

| Item | Valor |
|---|---|
| `sys_vendor` / `product_name` | Dell Inc. / Dell G15 5530 |
| `product_family` / `product_sku` | GSeries / 0BF8 |
| `board_name` | 0Y3X18 |
| BIOS | 1.36.0 (2026-08-26) |
| CPU | Intel Core i7-13650HX (Raptor Lake-HX) |
| GPU | NVIDIA GeForce RTX 3050 6GB Laptop (`0000:01:00.0`, device `0x25ec`) + Intel UHD |
| SO | Fedora 45, kernel 7.3.4-300.fc45, KDE Plasma 6.8.3 (Wayland) |
| SELinux | **Enforcing** |

Módulos relevantes carregados: `alienware_wmi`, `dell_pc`, `dell_laptop`, `dell_wmi`,
`dell_smbios`, `dell_wmi_ddv`, `dell_smm_hwmon`, `dell_wmi_sysman`, `intel_rapl_msr`,
`processor_thermal_rapl`, `int3400_thermal`, `nvidia*` e `acpi_call` (este carregado por
causa do AWCC).

### 2. Sensores e ventoinhas (hwmon)

**Regra:** os índices `hwmonN` mudam entre boots. A HAL localiza cada dispositivo lendo
`/sys/class/hwmon/hwmon*/name`. Os índices abaixo valem só para este boot.

| `name` | Índice neste boot | Dispositivo (alvo do symlink, relativo a `/sys`) |
|---|---|---|
| `alienware_wmi` | hwmon5 | `devices/platform/PNP0C14:0b/wmi_bus/wmi_bus-PNP0C14:0b/A70591CE-A997-11DA-B012-B622A1EF5492-34/hwmon/hwmon5` |
| `dell_ddv` | hwmon6 | `devices/platform/PNP0C14:08/wmi_bus/wmi_bus-PNP0C14:08/8A42EA14-4F2A-FD45-6422-0087F7A7E608-27/hwmon/hwmon6` |
| `dell_smm` | hwmon7 | `devices/platform/PNP0C14:07/wmi_bus/wmi_bus-PNP0C14:07/F1DDEE52-063C-4784-A11E-8A06684B9B01-25/hwmon/hwmon7` |
| `coretemp` | hwmon11 | `devices/platform/coretemp.0/hwmon/hwmon11` |
| `AC` | hwmon0 | `devices/platform/ACPI0003:00/power_supply/AC/hwmon0` |
| `BAT0` | hwmon1 | `devices/LNXSYSTM:00/LNXSYBUS:00/PNP0C0A:00/power_supply/BAT0/hwmon1` |
| `nvme` (×2), `spd5118` (×2), `iwlwifi_1`, `ucsi_source_psy_*`, `hidpp_battery_0` | diversos | irrelevantes para o ufo |

#### 2.1 `alienware_wmi` — fonte principal (driver `alienware-wmi-wmax`)

Valores lidos com o perfil `performance` (G-Mode) ativo:

| Atributo | Permissão | Valor | Observação |
|---|---|---|---|
| `fan1_label` / `fan2_label` | r | `CPU Fan` / `GPU Fan` | |
| `fan1_input` / `fan2_input` | r | 4991 / 4991 RPM | **acima** de `fan_max` |
| `fan1_min` / `fan2_min` | r | 0 / 0 | |
| `fan1_max` / `fan2_max` | r | 4800 / 4800 | |
| `fan1_boost` / `fan2_boost` | **rw** | 100 / 100 | ABI do kernel: inteiro 0–255 |
| `pwm1_auto_channels_temp` / `pwm2_…` | r | 1 / 2 | ventoinha 1 segue `temp1` e a 2 segue `temp2` |
| `temp1_label` / `temp1_input` | r | `CPU` / 57000 m°C | temperatura informada pelo EC |
| `temp2_label` / `temp2_input` | r | `GPU` / 44000 m°C | disponível mesmo com a dGPU dormindo |

Pela ABI do kernel, `fanN_boost` aproxima `pwm = pwm_base + boost/255 × (pwm_max − pwm_base)`,
e "em alguns dispositivos o controle manual só é confiável com o perfil `custom`". Os
experimentos E1 e E2 confirmam esse comportamento.

#### 2.2 `coretemp`

`temp1` = `Package id 0` (56000 m°C), mais um sensor por núcleo físico (`Core 0` … `Core 31`).
`tempN_crit` = `tempN_max` = 100000 m°C. **Fonte preferida para a temperatura da CPU.**

#### 2.3 `dell_ddv` — somente leitura

Ventoinhas `CPU Fan`/`Video Fan` (mesmo RPM do `alienware_wmi`) e 7 temperaturas: `CPU`,
`Unknown` (×2), `Video`, `SODIMM`, `SODIMM 2` e `Charger`. Os `tempN_min/max` valem 0, sem
significado.

#### 2.4 `dell_smm` (via WMI) — **somente leitura no ufo**

- `pwm1`/`pwm2` = 255 e `pwm1_enable`/`pwm2_enable` = 1, todos rw.
- `fanN_target` = `fanN_max`: 3700 (CPU) e 4000 (GPU), valores divergentes dos 4800 do
  `alienware_wmi`.
- `fanN_label` retorna `EINVAL` na leitura. A HAL deve tratar falha de leitura de rótulo como
  "sem rótulo".
- O ufo nunca escreve aqui: seria um segundo caminho de firmware disputando as mesmas
  ventoinhas com o WMAX.

### 3. Perfis de plataforma

Desde a introdução da classe `platform-profile`, este notebook expõe **dois handlers**:

| Classe | `name` | Dispositivo | `choices` | Valor atual |
|---|---|---|---|---|
| `platform-profile-0` | `alienware-wmi` | `devices/platform/PNP0C14:0b/…/A70591CE-…-34` | `low-power quiet balanced balanced-performance performance custom` | `performance` |
| `platform-profile-1` | `dell-pc` | `devices/faux/dell-pc` | `cool quiet balanced performance` | `performance` |

- O arquivo legado `/sys/firmware/acpi/platform_profile` mostra só a interseção das escolhas
  (`quiet balanced performance`) e escreve em **todos** os handlers.
- O índice `platform-profile-N` também é volátil: o handler é localizado por `name`.
- Decisão: o ufo escreve somente no handler `alienware-wmi`, porque é o único com `custom` e
  com G-Mode.

Mapeamento entre os modos do AWCC (códigos WMAX) e o kernel. O `thermalModes` do G15 5530 no
`database.json` do AWCC é `11001111`.

| Modo AWCC | Código WMAX | Perfil `alienware-wmi` | Suportado no G15 5530 |
|---|---|---|---|
| Quiet | 0xA3 | `quiet` | sim |
| Balanced | 0xA0 | `balanced` | sim |
| Performance | 0xA1 | `balanced-performance` | sim |
| Battery Saver | 0xA5 | `low-power` | sim |
| G-Mode | 0xAB | `performance` (o driver liga o G-Mode) | sim |
| Manual | 0x00 | `custom` | sim |
| Cool | 0xA2 | `cool` | não |
| Full Speed | 0xA4 | `performance` (modelos sem G-Mode) | não |

### 4. Limites de potência da CPU (Intel RAPL / powercap)

Existem duas interfaces de RAPL ativas ao mesmo tempo:

| Zona (`/sys/class/powercap/…`) | `name` | `enabled` | PL1 (`constraint_0`, long_term) | τ1 | PL2 (`constraint_1`, short_term) | τ2 | PL4 (`constraint_2`, peak_power) |
|---|---|---|---|---|---|---|---|
| `intel-rapl:0` (MSR) | package-0 | 1 | **60 000 000 µW** | 55 967 744 µs | **80 000 000 µW** | 2 440 µs | 242 000 000 µW |
| `intel-rapl-mmio:0` (MMIO) | package-0 | 1 | 116 000 000 µW | 55 967 744 µs | 116 000 000 µW | 2 440 µs | 242 000 000 µW |
| `intel-rapl:0:0` | core | 0 | 0 | 976 µs | — | — | — |
| `intel-rapl:0:1` | uncore | 0 | 0 | 976 µs | — | — | — |
| `intel-rapl:1` | psys | 0 | 0 | 55 967 744 µs | 338 000 000 µW | 976 µs | — |

- O **limite efetivo é o menor dos dois**: PL1 = min(60, 116) = 60 W e PL2 = min(80, 116) = 80 W.
- `constraint_0_max_power_uw` = 55 000 000 nas duas zonas. É o TDP (base power) informado pelo
  processador, **menor que o PL1 de fábrica (60 W)**, então não serve como teto de validação.
  `constraint_1_max_power_uw` = 0, ou seja, indisponível.
- `constraint_2_time_window_us` retorna `ENODATA`.
- `energy_uj` tem permissão `0400 root` (mitigação Platypus): a potência da CPU só pode ser
  calculada no daemon, a partir de deltas de energia. `max_energy_range_uj` = 262 143 328 850,
  usado para tratar o wraparound do contador.
- As constraints de PL1/PL2 são `rw` só para o root.

### 5. GPU NVIDIA (NVML)

| Item | Valor |
|---|---|
| Driver | módulo de kernel aberto 620.73.04 (`/proc/driver/nvidia/version`) |
| Biblioteca | `/lib64/libnvidia-ml.so.1` |
| Nós de dispositivo | `/dev/nvidia0`, `/dev/nvidiactl`, `/dev/nvidia-modeset`, `/dev/nvidia-uvm*` (todos `0666`) |
| Power limit | default 80 W; enforced 85 W (Dynamic Boost); limite configurado ("requested") não reportado (`N/A`, `NotSupported` no NVML); faixa reportada [1 W, 95 W] |
| Temperaturas | alvo 87 °C; slowdown 97 °C; shutdown 100 °C; máxima de operação 105 °C |
| Clocks máximos | gráfico/SM 2100 MHz; memória 7001 MHz; vídeo 1950 MHz |
| Application clocks | "Requested functionality has been deprecated" |
| Estado em idle | P8, ~8,5 W, 210 MHz |
| Runtime PM | `0000:01:00.0` em `active` com `control=auto`; o driver informa "Runtime D3 status: Disabled by default" |

Implicações:
- o piso de 1 W reportado não tem uso prático, então o piso real vem do `safety.toml`;
- application clocks estão depreciados, então o fallback de controle usa locked clocks;
- o limite configurado não pode ser lido de volta, então a escrita do power limit é aceita sem
  verificação e o drift desse knob não é detectável pelo NVML. Os locked clocks continuam sendo
  o mecanismo determinístico (E4);
- com RTD3 habilitado, consultas NVML acordariam a dGPU. A HAL checa
  `/sys/bus/pci/devices/<gpu>/power/runtime_status` antes de qualquer chamada.

### 6. Política de frequência da CPU (`intel_pstate`)

| Atributo | Valor | Observação |
|---|---|---|
| `status` | `active` (HWP) | |
| `no_turbo` | 0 | caminho do toggle de Turbo Boost; inverso: 1 = turbo desligado |
| `min_perf_pct` / `max_perf_pct` | **100** / 100 | `min_perf_pct=100` vem do tuned (`throughput-performance`): CPU no máximo mesmo em idle |
| `hwp_dynamic_boost` | 0 | |
| EPP (cpu0) / governor | `performance` / `performance` | definidos pelo tuned |

### 7. Fonte de energia

`/sys/class/power_supply/AC` (`type=Mains`, `online=1`) e `BAT0` (`status=Not charging`). A
HAL procura a fonte do tipo `Mains` em vez de assumir o nome `AC`.

### 8. Agentes que concorrem pelo mesmo hardware

| Serviço | Estado | O que faz | Impacto no ufo |
|---|---|---|---|
| `awccd` (AWCC 1.15.0) | ativo, habilitado | daemon root; escreve via `acpi_call` sob demanda e pela tecla G | o ufod entra em observe-only enquanto estiver ativo |
| `thermald` (`--adaptive`) | ativo | ajusta o RAPL segundo as tabelas DPTF | possível reversão silenciosa do PL1/PL2 (E3) |
| `tuned` + `tuned-ppd` | ativos | perfil `throughput-performance`: `[acpi] platform_profile=performance`, `min_perf_pct=100`, EPP performance. O `ppd.conf` tem `sysfs_acpi_monitor=true` e `battery_detection=true`, com perfil próprio na bateria | troca o platform profile (slider do KDE, AC/bateria) e o turbo |
| `nvidia-powerd` | ativo | Dynamic Boost | `set_power_management_limit` pode falhar ou não surtir efeito (E4) |
| `power-profiles-daemon` | não instalado | — | o `tuned-ppd` publica a mesma API (`net.hadess.PowerProfiles`, hoje em `performance`) |

### 9. Entrada — tecla G

- O AWCC lê eventos `EV_MSC/MSC_SCAN` no dispositivo "AT Translated Set 2 keyboard"
  (`/dev/input/by-path/platform-i8042-serio-0-event-kbd`): scancode 104 (0x68) é a tecla G e
  105 (0x69) é a tecla de luz.
- Existe também um dispositivo "Dell WMI hotkeys". Se ele emitir a tecla G, permitiria ouvir só
  as hotkeys, sem ver a digitação (E6).

### 10. Iluminação — fora do escopo

Não há controlador RGB (nenhum dispositivo USB `187c:0550`/`0551`). O backlight é de cor
única, em `/sys/class/leds/dell::kbd_backlight` (níveis 0–2), e o KDE já o controla via
UPower. Iluminação fica fora do escopo do v1 (ver `AWCC_PARITY.pt-BR.md`).

### 11. Implicações para o design

| Achado | Consequência (ver `ARCHITECTURE.pt-BR.md`) |
|---|---|
| Índices voláteis de hwmon e de platform-profile | descoberta por `name` (ADR-002) |
| Dois handlers de perfil + arquivo legado agregado | escrever só no handler `alienware-wmi` (ADR-001) |
| MSR + MMIO; `max_power_uw` < PL1 de fábrica | escrever no MSR, MMIO como teto externo, teto aprendido do firmware (ADR-005) |
| `energy_uj` só para root | potência da CPU calculada no daemon |
| Faixa NVML [1, 95] W com `nvidia-powerd` ativo | piso no `safety.toml`, fallback de locked clocks (ADR-006) |
| `thermald`, `tuned-ppd`, `awccd` ativos | detecção de conflitos, observe-only e reconciliação com contenção (ADR-007) |
| RPM acima de `fan_max` | % de ventoinha derivado e limitado a 100 |
| Tecla G no teclado interno | filtro no kernel com `EVIOCSMASK` (ADR-013) |

#### 11.1 Validação da HAL nesta máquina

Em 2026-12-06 a descoberta do `ufo-hal` rodou somente leitura contra o `/sys` real
(`cargo test -p ufo-hal -- --ignored --nocapture`). Ela encontrou todas as portas descritas
acima, sem avisos: o handler `alienware-wmi` (6 perfis, atual `performance`), as ventoinhas do
`alienware_wmi` (5016/5004 RPM, boost 100), a temperatura da CPU no `coretemp` "Package id 0"
(57 °C), a temperatura da GPU pelo EC (43 °C), RAPL MSR 60/80 W e MMIO 116/116 W (efetivo
60/80 W), `intel_pstate/no_turbo`, a fonte `Mains` (AC) e a dGPU (`active`). Ler `energy_uj`
sem root retornou `PermissionDenied`, como esperado.

Em 2026-12-08 o adaptador NVML rodou somente leitura contra a GPU real (mesmo comando, com a
feature `nvml` padrão). A dGPU estava `active`, então a sessão abriu durante a descoberta:
`NVML 13.620.73.04 (driver 620.73.04)` em `0000:01:00.0`, "NVIDIA GeForce RTX 3050 6GB Laptop
GPU", faixa de power limit [1 W, 95 W], padrão 80 W, clock gráfico máximo 2100 MHz e locked
clocks suportados (Ampere). Leituras em idle: 8,5 W, 49 °C, 210 MHz e limite enforced de 85 W.
O limite configurado voltou vazio (`NotSupported`), o que bate com o `nvidia-smi -q -d POWER`
("Requested Power Limit: N/A").

Em 2026-12-08 o daemon em modo somente leitura observou os limites RAPL do MSR em
**PL1 50 W / PL2 100 W** no `performance`, enquanto a fase 0 tinha registrado 60/80 W no mesmo
perfil. O firmware reprograma o RAPL em tempo de execução (provavelmente o Dynamic Boost do EC
equilibrando CPU e GPU). Consequências: o teto de firmware aprendido é o máximo observado por
versão de BIOS e cresce conforme o firmware revela valores, e limites de CPU custom podem ser
revertidos pelo EC; o reconciliador os reaplica com backoff e sinaliza `Contended` em vez de
brigar. O E3 deve registrar quando o EC muda esses valores.

---

## Parte B — Fase 0b: experimentos com escrita

### 12.0 Preparação e regras de segurança

1. **Não digite senhas enquanto o `evtest` estiver aberto** (E6): ele mostra todas as teclas.
2. Pare o AWCC durante os testes e religue-o no final:
   ```sh
   sudo systemctl stop awccd          # restauração: sudo systemctl start awccd
   ```
3. Mantenha `thermald`, `tuned` e `nvidia-powerd` rodando, exceto quando o passo pedir o
   contrário.
4. Se a CPU passar de 90 °C ou a GPU de 85 °C, interrompa o passo e volte ao perfil
   `balanced`. Qualquer valor alterado por estes testes volta ao padrão de firmware num reboot.
5. Cole estas funções auxiliares (somente leitura) no shell antes de começar:

```sh
ufo_aw()  { for h in /sys/class/hwmon/hwmon*; do [ "$(cat "$h/name")" = alienware_wmi ] && echo "$h"; done; }
ufo_awp() { for p in /sys/class/platform-profile/*; do [ "$(cat "$p/name")" = alienware-wmi ] && echo "$p"; done; }
ufo_snap() {
  local aw; aw=$(ufo_aw)
  for p in /sys/class/platform-profile/*; do printf '%s=%s ' "$(cat "$p/name")" "$(cat "$p/profile")"; done
  printf 'legado=%s\n' "$(cat /sys/firmware/acpi/platform_profile)"
  for z in intel-rapl:0 intel-rapl-mmio:0; do
    printf '%-18s PL1=%s PL2=%s\n' "$z" "$(cat /sys/class/powercap/$z/constraint_0_power_limit_uw)" \
      "$(cat /sys/class/powercap/$z/constraint_1_power_limit_uw)"
  done
  printf 'boost=%s/%s rpm=%s/%s temp(mC)=%s/%s no_turbo=%s ac=%s\n' \
    "$(cat "$aw/fan1_boost")" "$(cat "$aw/fan2_boost")" "$(cat "$aw/fan1_input")" "$(cat "$aw/fan2_input")" \
    "$(cat "$aw/temp1_input")" "$(cat "$aw/temp2_input")" \
    "$(cat /sys/devices/system/cpu/intel_pstate/no_turbo)" "$(cat /sys/class/power_supply/AC/online)"
}
AW=$(ufo_aw); AWP=$(ufo_awp); ufo_snap    # anote o estado inicial para restaurar no final
```

### E1 — Troca de perfil e efeitos colaterais

**Objetivo:** descobrir se o EC reprograma PL1/PL2 e os boosts ao trocar de perfil, se o
`dell-pc` acompanha a troca e quanto tempo o estado leva para assentar.

```sh
for p in low-power quiet balanced balanced-performance performance custom; do
  echo "== $p"; echo "$p" | sudo tee "$AWP/profile" >/dev/null
  sleep 2; ufo_snap; sleep 28; ufo_snap
done
echo balanced | sudo tee "$AWP/profile"
```

**Restauração:** voltar ao perfil inicial anotado. O tuned costuma reaplicar `performance`.

**Resultado:** _a preencher_ — tabela perfil → PL1/PL2 (MSR e MMIO), boosts, RPM após 30 s,
`dell-pc` e legado; algum valor mudou entre 2 s e 30 s?

### E2 — Semântica do fan boost

**Objetivo:** confirmar a faixa 0–255, se o boost exige `custom`, o efeito no RPM e se o valor
gravado é o valor lido de volta.

```sh
for p in balanced custom; do
  echo "$p" | sudo tee "$AWP/profile" >/dev/null; sleep 5
  for b in 0 128 255; do
    echo "$b" | sudo tee "$AW/fan1_boost" "$AW/fan2_boost" >/dev/null
    sleep 15; echo "== $p boost=$b"; ufo_snap
  done
done
echo balanced | sudo tee "$AWP/profile"
```

Também verifique: `echo 256 | sudo tee "$AW/fan1_boost"`, que deve retornar erro, e se o boost
continua valendo depois de voltar ao `balanced`.

**Resultado parcial (2026-12-09, da telemetria de uso real, ventoinha da GPU em `custom`, GPU entre
41 e 48 °C):**

| Boost bruto | RPM | Mantido por |
|---|---|---|
| 0 | 2300 | mais de 2 h |
| 64 (25 %) | cerca de 4060 | 30 s |
| 115 e 153 | 4995 | 1 min e 42 min |
| 100 | 4995 | 5 min |
| 255 (ventoinha da CPU) | 5000 | horas |

- Boost 0 em `custom` não para as ventoinhas: elas ficam em uma rotação de base.
- A rotação máxima chega em 100, não em 255. A fórmula do kernel acima superestima a faixa, então o
  ufod aprende a curva observando as ventoinhas e parte destes três pontos neste modelo.
- Entrar em `custom` zera os dois boosts, enquanto o G-Mode (`performance`) usa 100.

**Rotação de base (13/12/2026, de cerca de 17 h de telemetria, ventoinha da GPU em `custom` sem
reforço):** cerca de 2308 RPM, e nunca fora de 2290 a 2391, com a GPU de 39 a 54 °C e a CPU de 51 a
69 °C. Nessa faixa a base não acompanha a temperatura, então o "automático" precisa de uma curva em
software (ADR-019).

**Onde começa a rotação máxima (19/12/2026, pelo que o ufod aprendeu sozinho):** as duas ventoinhas
chegam a cerca de 5000 RPM com um reforço bruto de cerca de 102, de acordo com o ponto de referência
em 100. Qualquer reforço acima disso dá a mesma rotação, então desde a 0.7.0 100% quer dizer esse
ponto, e não 255 (ADR-020).

**Abaixo da rotação de base:** o `dell_smm` mostra três estados por ventoinha, `pwm` 0, 128 e 255.
Enquanto a ventoinha da GPU girava a cerca de 2300 RPM, o `pwm2` dela marcava 128, então a rotação
de base é o estado "baixo" do firmware. Em uma semana de telemetria, as ventoinhas só ficaram
paradas (0 RPM) perto de suspensões e retomadas. Ir abaixo da base, portanto, seria parar a
ventoinha, o que o ufo não tenta: o `dell_smm` continua somente leitura.

Em aberto: a rotação de base acima dessas temperaturas e o efeito do boost nos outros perfis.

### E3 — RAPL via MSR: read-after-write e reversões

**Objetivo:** medir a unidade de arredondamento e descobrir quem reverte o PL1 (EC, thermald,
troca de AC).

```sh
Z=/sys/class/powercap/intel-rapl:0
cat $Z/constraint_0_power_limit_uw $Z/constraint_1_power_limit_uw          # anote os originais
echo 45300000 | sudo tee $Z/constraint_0_power_limit_uw; cat $Z/constraint_0_power_limit_uw   # arredondamento?
echo 45000000 | sudo tee $Z/constraint_0_power_limit_uw
# (a) idle por 5 minutos
for i in $(seq 30); do ufo_snap | grep 'intel-rapl:0 '; sleep 10; done
# (b) sob carga: a potência do pacote deve estabilizar perto de 45 W
stress-ng --cpu 0 --timeout 120s & sudo turbostat --quiet --show PkgWatt,PkgTmp --interval 5 --num_iterations 24
# (c) tirar o carregador por 30 s, recolocar e rodar ufo_snap após cada troca
# (d) com o thermald parado, repetir o (b):
sudo systemctl stop thermald;  …;  sudo systemctl start thermald
```

**Restauração:** gravar os valores originais (ou reiniciar).

**Resultado:** _a preencher_ — valor lido depois de gravar 45 300 000; o PL1 foi revertido em
(a), (b), (c) ou numa troca de perfil? Por quem? A escrita retornou erro (ex.: EACCES por
bloqueio do BIOS)?

### E4 — GPU: power limit e locked clocks

**Objetivo:** descobrir se o power limit é aplicável com o `nvidia-powerd` ativo e se os locked
clocks funcionam como fallback. Aqui o `nvidia-smi` é só ferramenta manual.

```sh
nvidia-smi -q -d POWER | grep -i limit
sudo nvidia-smi -pl 60; nvidia-smi -q -d POWER | grep -i limit
# sob carga de GPU (jogo/benchmark com offload NVIDIA), observe:
nvidia-smi --query-gpu=power.draw,enforced.power.limit,clocks.gr,temperature.gpu --format=csv -l 1
sudo nvidia-smi -pl 80                                # restaurar o default
sudo nvidia-smi -lgc 300,1200                         # locked clocks
#   … repetir a observação sob carga …
sudo nvidia-smi -rgc                                  # restaurar
sudo systemctl stop nvidia-powerd; sudo nvidia-smi -pl 60; …; sudo systemctl start nvidia-powerd
```

Já se sabe (somente leitura, 2026-12-08): o limite configurado não é reportado ("Requested Power
Limit: N/A"), então verifique primeiro se o `-pl` é aceito.

**Resultado:** _a preencher_ — `-pl` retornou erro? O `enforced.power.limit` mudou? Os locked
clocks limitaram clock e potência? Algum desses comportamentos muda com o `nvidia-powerd`
parado?

### E5 — Suspend/resume

**Objetivo:** descobrir o que o firmware reseta ao voltar da suspensão.

```sh
echo custom | sudo tee "$AWP/profile"; echo 128 | sudo tee "$AW/fan1_boost"
echo 45000000 | sudo tee /sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw
echo 1 | sudo tee /sys/devices/system/cpu/intel_pstate/no_turbo
ufo_snap; systemctl suspend
# depois de acordar:
ufo_snap
```

**Restauração:** `balanced`, `no_turbo=0` e os PL originais.

**Resultado:** _a preencher_ — quais valores sobreviveram ao resume?

### E6 — Tecla G

**Objetivo:** descobrir o scancode e o keycode da tecla G e qual dispositivo os emite. Isso
viabiliza o filtro `EVIOCSMASK` sem expor a digitação ao daemon.

```sh
sudo dnf install evtest
sudo evtest /dev/input/by-path/platform-i8042-serio-0-event-kbd   # pressione G e a tecla de luz; Ctrl+C
sudo evtest      # escolha "Dell WMI hotkeys" e pressione G de novo
udevadm info /dev/input/by-path/platform-i8042-serio-0-event-kbd | grep -E 'KEYBOARD_KEY|ID_INPUT_KEY'
```

**Resultado (13/12/2026, lido sem root do `udevadm` e de `/proc/bus/input/devices`):** o
mapeamento já existe. O `60-keyboard.hwdb` do systemd 258 e dos mais novos dá ao scancode 0x68 o
código `KEY_PERFORMANCE` (701) em todo Dell, e o mapa de teclas do "AT Translated Set 2 keyboard"
tem o bit 701 ligado, ou seja, o kernel aceitou. A tecla G chega, portanto, como um `EV_KEY`
comum. Em aberto: se o "Dell WMI hotkeys" também emite algo.

O filtro do `ufo-hal` foi conferido no mesmo dia numa máquina virtual com o kernel deste notebook
(7.3.8) e um teclado i8042 emulado. Digitando `s e n h a`, a tecla mapeada para 701 e `1`, nessa
ordem, um leitor comum recebeu todas as teclas e scancodes, e o descritor filtrado recebeu só o
aperto e a soltura da 701.

### E7 — Turbo Boost versus tuned

```sh
echo 1 | sudo tee /sys/devices/system/cpu/intel_pstate/no_turbo
stress-ng --cpu 0 --timeout 30s & sudo turbostat --quiet --show Bzy_MHz,PkgWatt --interval 5 --num_iterations 6
# troque o perfil no slider de energia do KDE e verifique se o no_turbo foi reescrito
cat /sys/devices/system/cpu/intel_pstate/no_turbo
echo 0 | sudo tee /sys/devices/system/cpu/intel_pstate/no_turbo
```

**Resultado:** _a preencher_ — clock e potência com o turbo desligado; o tuned reescreve o
`no_turbo`?

### E8 — Escrita na classe versus no legado, e a reação do tuned-ppd

```sh
echo balanced-performance | sudo tee "$AWP/profile"; sleep 3; ufo_snap   # o legado vira "custom"?
busctl --system get-property net.hadess.PowerProfiles /net/hadess/PowerProfiles net.hadess.PowerProfiles ActiveProfile
# troque o perfil pelo slider do KDE e rode ufo_snap: quais handlers mudaram?
echo balanced | sudo tee /sys/firmware/acpi/platform_profile; sleep 3; ufo_snap   # escrita no legado
```

**Resultado:** _a preencher_ — o legado vira `custom` quando os handlers divergem? O
`tuned-ppd` reage a isso? O slider do KDE escreve no legado (os dois handlers)?

### 12.9 Encerramento

```sh
echo balanced | sudo tee "$AWP/profile"      # ou o perfil inicial anotado
sudo systemctl start awccd                   # se ainda for usar o AWCC
```
