<img src="../packaging/icons/ufo.svg" width="64" height="64" alt="Ícone do ufo" align="right">

# Instalando o ufo e validando no hardware

[English](INSTALL.md) | **Português (Brasil)**

O ufo é distribuído como `.rpm` e `.deb`, que trazem o daemon, a CLI e a interface gráfica, e
como AppImage, que traz só a interface. Todos os passos abaixo são reversíveis; a seção 5 explica
como voltar ao AWCC.

## 1. Instalar os pacotes

| Pacote | Distribuições |
|---|---|
| `ufo-<versão>-1.x86_64.rpm` | Fedora 40 ou mais novo |
| `ufo_<versão>-1_amd64.deb` | Debian 13 ou mais novo, Ubuntu 24.04 ou mais novo |
| `ufo_<versão>_amd64.AppImage` | só a interface, em qualquer distribuição recente |

```sh
sudo dnf install ./ufo-0.7.0-1.x86_64.rpm      # Fedora
sudo apt install ./ufo_0.7.0-1_amd64.deb       # Debian, Ubuntu
```

O pacote habilita e inicia o `ufod`. Enquanto o `awccd` do AWCC roda, o ufod fica em
observe-only: migre antes (seção 3). O `/etc/ufo/safety.toml` é um arquivo de configuração, então
as atualizações preservam suas edições.

O AppImage precisa do daemon do `.rpm` ou do `.deb`. Sem ele, a interface abre o Diagnóstico, onde
**Install package…** instala um pacote do ufo baixado, via PackageKit, depois de pedir sua senha.

A interface segue o idioma do sistema (português para locales `pt*`, inglês nos demais); o
seletor de idioma no fim da barra lateral permite trocar. O seletor de tema ao lado alterna entre
claro, escuro e o tema do sistema.

### Ícone na bandeja

Fechar a janela mantém o ufo na bandeja. O menu do ícone troca entre os perfis do firmware e os
seus perfis confirmados, e **Sair** encerra o aplicativo. Para desativar, use **Manter na bandeja
ao fechar**, na barra lateral. De qualquer forma, o ufod mantém seus ajustes aplicados: ele não
precisa do aplicativo.

| Ambiente | O que precisa |
|---|---|
| KDE Plasma, Xfce, Cinnamon, MATE | nada |
| GNOME do Ubuntu | nada; a extensão já vem ativada |
| GNOME no Fedora, Debian e outros | a extensão **AppIndicator and KStatusNotifierItem Support** |

O GNOME sozinho não mostra ícones de bandeja. Instale a extensão, saia da sessão, entre de novo e
ative-a:

```sh
sudo dnf install gnome-shell-extension-appindicator     # Fedora
sudo apt install gnome-shell-extension-appindicator     # Debian
gnome-extensions enable appindicatorsupport@rgcjonas.gmail.com
```

Sem bandeja, fechar a janela encerra o ufo, e a barra lateral avisa. Depois de atualizar o pacote,
saia do ufo pela bandeja e abra de novo: uma cópia que já estava aberta continua na versão antiga.

### Tecla G

Apertar a tecla G liga o G-Mode; apertar de novo traz de volta os ajustes de antes. Para desativar,
use a página **Perfis** ou `ufoctl gmode key off`.

Para isso o ufod lê o teclado interno, mas o kernel esconde dele todas as outras teclas, então ele
nunca vê o que você digita. `ufoctl gmode key` diz se está funcionando. No Debian 13 e no Ubuntu
24.04, a tecla recebe seu código de uma regra do pacote do ufo. Programas que tomam o teclado para
si, como o keyd, ficam também com a tecla G.

### Curvas das ventoinhas

Assim que o ufo controla as ventoinhas, cada uma tem o reforço que você definiu ou segue a própria
curva. Desenhe as curvas em **Controle ao vivo → Curvas das ventoinhas**, ou com
`ufoctl curve set 1 60=0% 75=50% 85=100%`. Para usá-las em todas, ligue **Usar as curvas do ufo**
(`ufoctl set --thermal custom`). Perto do limite do watchdog as ventoinhas vão ao reforço máximo,
diga a curva o que disser, e quando o ufod para, o firmware reassume.

### Gerar os pacotes

Para gerar os pacotes você mesmo, rode `packaging/build.sh`; eles ficam em `target/packages/`.

## 2. Instalar à mão (desenvolvimento)

```sh
cargo build --release -p ufo-daemon -p ufo-cli
```

Os binários vão para `/usr/local/bin`; um drop-in aponta a unit para eles. O polkit lê ações
apenas de `/usr/share/polkit-1/actions`.

```sh
sudo install -Dm755 target/release/ufod   /usr/local/bin/ufod
sudo install -Dm755 target/release/ufoctl /usr/local/bin/ufoctl
sudo install -Dm644 packaging/systemd/ufod.service /etc/systemd/system/ufod.service
sudo mkdir -p /etc/systemd/system/ufod.service.d
printf '[Service]\nExecStart=\nExecStart=/usr/local/bin/ufod\nExecStopPost=\nExecStopPost=-/usr/local/bin/ufod --release-fans\n' \
  | sudo tee /etc/systemd/system/ufod.service.d/local.conf
sudo install -Dm644 packaging/polkit/io.github.lucastelso.Ufo1.conf \
  /etc/dbus-1/system.d/io.github.lucastelso.Ufo1.conf
sudo install -Dm644 packaging/polkit/io.github.lucastelso.ufo.policy \
  /usr/share/polkit-1/actions/io.github.lucastelso.ufo.policy
sudo install -Dm644 packaging/config/safety.toml /etc/ufo/safety.toml
sudo restorecon -R /usr/local/bin/ufod /usr/local/bin/ufoctl /etc/systemd/system/ufod.service* \
  /etc/dbus-1/system.d/io.github.lucastelso.Ufo1.conf /etc/ufo \
  /usr/share/polkit-1/actions/io.github.lucastelso.ufo.policy
sudo systemctl daemon-reload
sudo systemctl reload dbus
```

O `/etc/ufo/safety.toml` guarda os limites rígidos; ele só é lido na partida, então reinicie o
ufod depois de editá-lo. Um arquivo inválido mantém o ufod em observe-only.

## 3. Migrar do AWCC

O ufod se recusa a escrever enquanto o `awccd` roda, porque o AWCC escreve no mesmo hardware via
`acpi_call`. O ufo não precisa de nenhum dos dois.

```sh
sudo systemctl disable --now awccd
sudo modprobe -r acpi_call
sudo mv /etc/modules-load.d/acpi_call.conf /etc/modules-load.d/acpi_call.conf.disabled
```

Opcional: o perfil `throughput-performance` do tuned (escolhido pelo modo de energia
"desempenho" do desktop) mantém `min_perf_pct=100`, e a CPU nunca desacelera. O `ufoctl doctor`
avisa sobre isso; um modo de energia equilibrado baixa as temperaturas em idle.

**power-profiles-daemon e tuned-ppd.** O ufo não precisa de nenhum dos dois: ele mesmo escreve
o perfil de plataforma. O Fedora 41 em diante traz o `tuned-ppd`, que substitui o
`power-profiles-daemon` (os dois pacotes conflitam) e atende ao mesmo controle de energia do
desktop; Debian e Ubuntu trazem o `power-profiles-daemon`. Deixe instalado o que já estiver. O
ufod acompanha as trocas de perfil feitas pelo controle e mantém seus próprios ajustes de CPU,
ventoinhas e GPU.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/diagnostics-pt-BR-dark.png">
  <img alt="A página de Diagnóstico lista os serviços que mexem no mesmo hardware, o que cada um faz e se importa para o ufo" src="images/diagnostics-pt-BR-light.png" width="700">
</picture>

## 4. Iniciar

Os pacotes fazem isso na instalação. Depois de uma instalação manual:

```sh
sudo systemctl enable --now ufod
ufoctl doctor
ufoctl status
journalctl -u ufod -b
```

O `ufoctl status` deve dizer `control allowed`. Caso contrário, ele lista por que o ufod
continua em observe-only.

## 5. Voltar ao AWCC

Remova o pacote (`sudo dnf remove ufo`, ou `sudo apt purge ufo`, que também apaga a telemetria e
os perfis salvos) ou, numa instalação manual:

```sh
sudo systemctl disable --now ufod
sudo mv /etc/modules-load.d/acpi_call.conf.disabled /etc/modules-load.d/acpi_call.conf
sudo modprobe acpi_call
sudo systemctl enable --now awccd
```

Parar o ufod faz rollback de um experimento em andamento antes. Reinicie a máquina para ter
certeza de que os valores do firmware voltaram.

## 6. Validação no hardware

Rode os passos em ordem e guarde as saídas; elas completam o inventário de hardware. Se a CPU
passar de 90 °C ou a GPU de 85 °C fora do passo 6.3, pare com `ufoctl restore-defaults`.

### 6.1 Inventário e leituras

```sh
ufoctl doctor
ufoctl caps
ufoctl telemetry tail --count 10
sensors; nvidia-smi --query-gpu=power.draw,temperature.gpu,clocks.gr --format=csv
```

Esperado: as capabilities batem com o `HARDWARE_DISCOVERY.pt-BR.md`, as leituras concordam com o
`sensors` e o `nvidia-smi`, e o `cpu.power` agora aparece (o root consegue ler o contador de
energia do RAPL).

### 6.2 Limites da CPU voltam sem confirmação

```sh
ufoctl experiment start --pl1 35 --pl2 45 --timeout 30 --no-wait
cat /sys/class/powercap/intel-rapl:0/constraint_{0,1}_power_limit_uw   # 35000000, 45000000
sleep 35
cat /sys/class/powercap/intel-rapl:0/constraint_{0,1}_power_limit_uw   # valores anteriores
ufoctl events --since 5m
```

Esperado: os valores mudam, voltam depois de 30 s e os eventos mostram `rolled back: timeout`.
Se o firmware reescrever os limites durante os 30 s, os eventos mostram `external_override`.

### 6.3 Watchdog térmico

Abaixe o limiar da CPU temporariamente e carregue a CPU com ajustes custom
(`sudo dnf install stress-ng`, se precisar):

```sh
sudo sed -i 's/^cpu_critical_c = .*/cpu_critical_c = 70.0/' /etc/ufo/safety.toml
sudo systemctl restart ufod
ufoctl experiment start --pl1 45 --pl2 60 --timeout 120 --no-wait
stress-ng --cpu 0 --timeout 60s
ufoctl events --since 5m
sudo install -m644 packaging/config/safety.toml /etc/ufo/safety.toml
sudo systemctl restart ufod
```

Esperado: depois de 10 s a 70 °C ou mais, `watchdog_tripped`, o experimento revertido
(`watchdog`) e o perfil de volta ao `balanced`; o `ufoctl status` mostra o cooldown.

### 6.4 Reconciliação ao trocar AC/bateria

```sh
ufoctl experiment start --pl1 40 --pl2 60          # responda y para manter
# desconecte o carregador, espere 15 s, reconecte, espere 15 s
ufoctl events --since 5m
ufoctl status
```

Esperado: eventos `external_override` seguidos dos limites reaplicados, ou `contended` se o
firmware insistir em revertê-los. Desfaça com `ufoctl restore-defaults`.

### 6.5 GPU sob carga

```sh
ufoctl experiment start --gpu-power 60 --gpu-clocks 300-1200 --timeout 120 --no-wait
# inicie uma carga na GPU (um jogo ou benchmark na GPU NVIDIA) e acompanhe:
nvidia-smi --query-gpu=power.draw,enforced.power.limit,clocks.gr --format=csv -l 1
ufoctl events --since 5m
```

Esperado: o clock fica em 1200 MHz ou menos. Se o power limit não for aceito, o daemon registra
que os locked clocks garantem o alvo (`journalctl -u ufod -b`).

### 6.6 Suspensão

```sh
ufoctl experiment start --pl1 35 --pl2 45 --timeout 120 --no-wait
systemctl suspend
# depois de voltar:
ufoctl events --since 5m          # rolled back: suspend
```

### 6.7 Reinício

```sh
ufoctl profile save frio --pl1 40 --pl2 60
ufoctl profile try frio           # responda y
sudo reboot                       # só confirmado: não é restaurado
ufoctl events --since 10m
ufoctl profile boot-validate frio
sudo reboot                       # validado para boot: é restaurado
ufoctl status

ufoctl profile boot-validate frio --off
ufoctl remember on
ufoctl set --fan 1=50% --fan 2=50%
sudo reboot                       # lembrado: é restaurado; confira de novo um minuto após o login
ufoctl status
ufoctl events --since 10m
```

O ambiente gráfico aplica o próprio modo de energia no login. Com um modo restaurado, o ufod
devolve o seu e registra um evento `external_override`; depois disso o controle de energia do
ambiente funciona como sempre.

### 6.8 Tecla G

```sh
ufoctl set --fan 1=50%
ufoctl gmode key                  # on: the G key toggles G-Mode
# aperte G, espere 2 s, aperte de novo
ufoctl status
ufoctl events --since 5m
```

Esperado: `performance` depois do primeiro toque, e os ajustes manuais de volta depois do segundo.

### 6.9 Curvas das ventoinhas

```sh
ufoctl set --thermal custom
ufoctl curve show
stress-ng --cpu 0 --timeout 120s &            # as ventoinhas aceleram com a temperatura
ufoctl telemetry tail --count 180
sudo systemctl kill -s KILL ufod; sleep 1.5; cat /sys/class/platform-profile/*/profile
sleep 5; ufoctl status
journalctl -u ufod --since -1min
ufoctl set --auto
```

Esperado: o reforço e a rotação sobem com a temperatura da CPU e depois descem devagar; em 100%, o
reforço bruto em `ufoctl status` fica em cerca de 100 no G15 5530, não em 255. No Controle ao vivo,
cada slider de ventoinha anda de 1 em 1%, de cerca de 2300 a cerca de 5000 RPM. Após o kill,
o journal diz que o firmware controla as ventoinhas de novo, e o ufod reiniciado reassume o modo.

### 6.10 Sistema

```sh
systemd-analyze security ufod.service
sudo ausearch -m avc -ts boot | grep -i ufo
ps -o rss,pcpu,cmd -C ufod
```

Esperado: nível de exposição por volta de 1,3 (é 1,3 na análise offline), nenhuma negação do
SELinux, RSS abaixo de uns 20 MB e CPU abaixo de 0,5 %.
