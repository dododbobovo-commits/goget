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

## Выпуск через GitHub Releases

Обновления берутся из последнего релиза репозитория
`https://github.com/dododbobovo-commits/goget/releases/latest/download/latest.json` — адрес зашит в
`src-tauri/src/update.rs` (`DEFAULT_URL`), так что и локальные сборки его знают. CI подставляет адрес
своего репозитория (`GOGET_UPDATE_URL`), поэтому форк обновляется из своих релизов. Поле «Адрес
обновлений» в настройках нужно только для своего сервера.

Один раз:

1. Репозиторий (или хотя бы его релизы) должен быть **публичным** — иначе тестировщики не скачают
   ни `latest.json`, ни установщики.
2. Секреты репозитория (Settings → Secrets and variables → Actions):
   `TAURI_SIGNING_PRIVATE_KEY` — **содержимое** `%USERPROFILE%\.tauri\goget-updater.key`,
   `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` — пустой, если ключ без пароля. По желанию — ключи Android и
   сертификат Windows (см. таблицу выше).

Каждый выпуск:

1. Поднять версию в `package.json`, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`, дописать
   раздел `## [x.y.z]` в `CHANGELOG.md` (он станет текстом «что нового»).
2. `git tag vX.Y.Z && git push origin vX.Y.Z`.
3. CI соберёт Windows / Linux / macOS / Android, подпишет файлы обновлений, соберёт `latest.json`
   (`scripts/make-latest-json.mjs`) и опубликует релиз. Приложения увидят его при следующем запуске
   (или по кнопке «Проверить обновления»).

Что делает клиент: скачивает `latest.json`, сравнивает версию со своей; если новее — скачивает файл
для своей платформы и **проверяет подпись** ключом из `tauri.conf.json`. Не совпала — файл не
ставится. ПК: установщик ставит новую версию и перезапускает GoGet. Android: APK сохраняется в
«Загрузки/GoGet» и открывается системный установщик (Android дополнительно требует, чтобы APK был
подписан тем же ключом, что и установленный).

Формат `latest.json` (собирается автоматически):

```json
{
  "version": "0.9.1",
  "notes": "Что нового",
  "pub_date": "2026-12-10T12:00:00Z",
  "platforms": {
    "windows-x86_64": { "signature": "<содержимое .sig>", "url": "https://…/GoGet_0.9.1_x64-setup.exe" },
    "android-aarch64": { "signature": "<…>", "url": "https://…/GoGet_0.9.1_arm64.apk" }
  }
}
```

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
