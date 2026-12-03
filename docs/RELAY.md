# Свой релей для GoGet (бесплатно)

## Зачем он нужен

GoGet сначала пробует соединить два компьютера **напрямую** (UDP hole punching). Если это не
получается (строгий NAT, корпоративный файрвол), трафик идёт через **релей**.

* Релей **не может прочитать** данные: шифрование сквозное (QUIC + TLS 1.3, ключи есть только у
  двух собеседников).
* Релей видит **метаданные**: какие два ID общаются, когда и сколько байт.

По умолчанию GoGet использует бесплатные публичные релеи команды iroh (n0). Если вы не хотите,
чтобы даже метаданные шли через чужие серверы, поднимите свой.

В настройках можно указать **несколько** релеев через запятую — второй и следующие работают как
запасные. Надёжнее всего, когда у собеседников есть хотя бы один общий релей (в одной локальной
сети они найдут друг друга и без него — через mDNS).

## Бесплатный вариант: Oracle Cloud Always Free + DuckDNS

Что понадобится:

1. **Виртуальная машина.** Oracle Cloud «Always Free» (бессрочно бесплатно: ВМ Ampere A1 или
   AMD Micro). Подойдёт и любой VPS за $3–5 в месяц.
2. **Доменное имя.** Бесплатный поддомен на [duckdns.org](https://www.duckdns.org), например
   `my-goget.duckdns.org`, направленный на публичный IP вашей ВМ.
3. **Открытые порты:** TCP 80 (для выпуска сертификата Let's Encrypt), TCP 443 (релей), UDP 7842
   (QUIC address discovery, необязательно). Откройте их и в Security List облака, и в файрволе
   ВМ (`sudo iptables` / `ufw`).

### Установка на ВМ (Ubuntu)

```bash
# 1. Rust
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source ~/.cargo/env

# 2. Релей iroh (версия должна совпадать по мажору с iroh в GoGet — сейчас 1.x)
cargo install iroh-relay --features server --locked

# 3. Конфиг
sudo mkdir -p /etc/iroh-relay /var/lib/iroh-relay
sudo tee /etc/iroh-relay/relay.toml >/dev/null <<'EOF'
enable_relay = true
http_bind_addr = "[::]:80"
enable_quic_addr_discovery = true

[tls]
cert_mode = "LetsEncrypt"
hostname = "my-goget.duckdns.org"
contact = "admin@example.com"
prod_tls = true
cert_dir = "/var/lib/iroh-relay/certs"
EOF

# 4. Сервис systemd
sudo tee /etc/systemd/system/iroh-relay.service >/dev/null <<EOF
[Unit]
Description=iroh relay for GoGet
After=network-online.target

[Service]
ExecStart=$HOME/.cargo/bin/iroh-relay --config-path /etc/iroh-relay/relay.toml
Restart=always
AmbientCapabilities=CAP_NET_BIND_SERVICE

[Install]
WantedBy=multi-user.target
EOF
sudo systemctl daemon-reload && sudo systemctl enable --now iroh-relay
```

Проверка: откройте в браузере `https://my-goget.duckdns.org/`. Должна ответить страница релея.

> Названия полей конфига могут меняться между версиями `iroh-relay`. Если сервис не стартует,
> посмотрите `iroh-relay --help` и пример конфига в репозитории
> [n0-computer/iroh](https://github.com/n0-computer/iroh/tree/main/iroh-relay).

### Подключение GoGet к своему релею

В GoGet откройте **Настройки → Свой релей** и введите `https://my-goget.duckdns.org`, затем
перезапустите программу. **Оба** собеседника должны указать один и тот же релей.

Чтобы вернуться к публичным релеям, очистите поле.

## Что остаётся у n0 даже со своим релеем

Чтобы собеседник нашёл вас по одному ID, GoGet публикует запись «ID → адрес релея и IP» в
DNS-сервисе iroh (`dns.iroh.link`, протокол pkarr). Запись подписана вашим ключом, подделать её
нельзя, но сам факт «такой ID онлайн за таким IP» сервис видит. Файлы и сообщения через него не
проходят. Полностью автономная схема (свой DNS-сервер `iroh-dns-server`) возможна, но для передачи
сборок тестировщикам обычно избыточна.
