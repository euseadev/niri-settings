# niri-settings

CachyOS üzerinde kullandığım [niri](https://github.com/YaLTeR/niri) ve [Noctalia](https://noctalia.dev) ayarları.
niri 26.04 ve Noctalia 5.8.0 ile kullanıldı.

## İçindekiler

`home/` klasörü ev dizinini birebir yansıtır.

| Yol | Ne |
| --- | --- |
| `home/.config/niri/` | niri ayarları: tuşlar, kurallar, animasyonlar, ekran, giriş |
| `home/.config/noctalia/` | Noctalia ayarları ve bar düzeni |
| `home/.local/state/noctalia/` | Noctalia'nın ayar penceresinden yapılan ayarlar |
| `home/.local/share/noctalia/plugins/agent_bar` | Bar'da çalışan Claude Code ve Codex oturumları |
| `home/.local/share/noctalia/plugins/mullvad` | Bar'da Mullvad VPN durumu |
| `home/.local/share/noctalia/plugins/wraith_mouse` | Bar'da Wraith W1 mouse pili |
| `home/.local/bin/wraith-deck` | Wraith W1 dock'unun tuşları ve düğmesi (servisi ve `etc/` altındaki udev kuralıyla) |
| `home/.config/alacritty/` | Alacritty ayarları |
| `emoji-secici/` | `Mod+.` ile açılan emoji seçici (Rust) |
| `agent-bar-hooks/` | `agent_bar` için Claude Code ve Codex hook'ları |

## Kurulum

Var olan dosyaların üzerine yazar, önce kendi ayarlarını yedekle.

```sh
git clone https://github.com/euseadev/niri-settings
cd niri-settings
cp -r home/. ~/
```

Dosyalarda `/home/eusea` geçen yollar var, kendi kullanıcı adınla değiştir:

```sh
grep -rn /home/eusea .
```

`config.kdl` içindeki `xwayland-satellite` bloğu elle derlenmiş bir sürümü gösterir.
Sende o dosya yoksa bloğu sil, niri paketteki sürümü kullanır.

### Emoji seçici

`wtype`, Noto Sans ve Noto Color Emoji gerekir.

```sh
cd emoji-secici
cargo build --release
install -Dm755 target/release/emoji-secici ~/.local/bin/emoji-secici
```

### Wraith W1

```sh
sudo cp etc/udev/rules.d/70-wraith-w1.rules /etc/udev/rules.d/
sudo udevadm control --reload && sudo udevadm trigger
systemctl --user enable --now wraith-deck
```

### agent_bar hook'ları

`agent-bar-hooks/claude-settings.json` içindeki `hooks` bölümünü `~/.claude/settings.json` dosyana ekle.
Codex için `codex-hooks.json` dosyasını `~/.codex/hooks.json` olarak kopyala.

## Repoda olmayanlar

Duvar kağıtları, pano ve bildirim geçmişi, derlenmiş programlar.
