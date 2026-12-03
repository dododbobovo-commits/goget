# Как выпускать GoGet

## Ключи (хранятся вне репозитория)

| Что | Где лежит | Как сделать |
|---|---|---|
| Ключ подписи обновлений (minisign) | `%USERPROFILE%\.tauri\goget-updater.key` (без пароля, создан для разработки) | `npx tauri signer generate -w <путь>` — для релиза лучше с паролем. Публичная часть уже в `src-tauri/tauri.conf.json` (`plugins.updater.pubkey`). **Потеря ключа = нельзя выпустить обновление старым установкам.** Сделайте резервную копию. |
| Android release keystore | `src-tauri/gen/android/keystore.properties` (в `.gitignore`) или секреты CI | `keytool -genkeypair -v -keystore goget-release.jks -keyalg RSA -keysize 4096 -validity 10000 -alias goget` |
| Сертификат подписи кода Windows | секреты CI `WINDOWS_CERTIFICATE` (base64 .pfx) и `WINDOWS_CERTIFICATE_PASSWORD` | OV-сертификат у CA или Azure Trusted Signing. Без него SmartScreen предупреждает при установке. |
| macOS | — | Нужен Apple Developer ID (99 $/год) для подписи и нотаризации. Пока CI собирает неподписанный `.dmg`. |

`keystore.properties`:

```properties
storeFile=C:/path/to/goget-release.jks
storePassword=...
keyAlias=goget
keyPassword=...
```

Без него релизный APK подписывается отладочным ключом — годится для тестировщиков, но обновить
такой APK поверх версии с другим ключом нельзя (Android требует тот же ключ).

## Выпуск

1. Обновить версию в `package.json`, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json` и
   `CHANGELOG.md`.
2. `git tag v0.9.0 && git push --tags` — CI соберёт Windows / Linux / macOS / Android. Если в
   секретах есть `TAURI_SIGNING_PRIVATE_KEY`, рядом с установщиками появятся `.sig`.
3. Собрать `latest.json` для обновлятора и выложить его вместе с установщиками на любой
   HTTPS-хостинг (GitHub Releases, свой сервер):

   ```json
   {
     "version": "0.9.1",
     "notes": "Что нового",
     "pub_date": "2026-12-10T12:00:00Z",
     "platforms": {
       "windows-x86_64": { "signature": "<содержимое .sig>", "url": "https://…/GoGet_0.9.1_x64-setup.exe" },
       "linux-x86_64": { "signature": "<…>", "url": "https://…/GoGet_0.9.1_amd64.AppImage" }
     }
   }
   ```

4. Тестировщикам — адрес `latest.json` в «Настройки → Адрес обновлений». Приложение само ничего не
   проверяет, пока адрес не задан.

Локально подписанные пакеты обновлений:

```powershell
$env:TAURI_SIGNING_PRIVATE_KEY = "$env:USERPROFILE\.tauri\goget-updater.key"
npx tauri build --config '{\"bundle\":{\"createUpdaterArtifacts\":true}}'
```

## Совместимость

`PROTOCOL_VERSION` (src-tauri/src/proto.rs) меняется только при несовместимом изменении
протокола. Узел с другой версией получает отказ с кодом `outdated`, и пользователь видит «обновите
GoGet». Добавление необязательных полей (`#[serde(default)]`) версию не меняет.

Формат файлов данных — `SCHEMA_VERSION` в `store.rs`; новая версия = новая ветка в `migrate()` и
тест загрузки старого файла.
