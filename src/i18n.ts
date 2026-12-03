// UI language. The Russian text in the code is the source and the lookup key; other languages are
// dictionaries keyed by it (surrounding whitespace is kept, the key is matched trimmed). A missing
// entry falls back to Russian, so an untranslated string is visible but never breaks the UI.
// Changing the language reloads the window: tables built at module load pick it up that way.

export type Lang = "ru" | "en";

const KEY = "goget.lang";

function detect(): Lang {
  const saved = localStorage.getItem(KEY);
  if (saved === "ru" || saved === "en") return saved;
  return navigator.language.toLowerCase().startsWith("ru") ? "ru" : "en";
}

export const lang: Lang = detect();
document.documentElement.lang = lang;

export function setLang(l: Lang) {
  localStorage.setItem(KEY, l);
  location.reload();
}

export function tr(s: string): string {
  if (lang === "ru") return s;
  const k = s.trim();
  const v = EN[k];
  return v === undefined ? s : s.replace(k, v);
}

/** Translate a string with {placeholders}: trf("Выдать {n} участникам", { n: 3 }). */
export function trf(s: string, vars: Record<string, string | number>): string {
  return tr(s).replace(/\{(\w+)\}/g, (m, k: string) => (k in vars ? String(vars[k]) : m));
}

/** Russian-style plural picker that also works for English (one / other). */
export function pluralForm(n: number, one: string, few: string, many: string): string {
  if (lang === "en") return n === 1 ? one : many;
  const m10 = n % 10;
  const m100 = n % 100;
  if (m10 === 1 && m100 !== 11) return one;
  if (m10 >= 2 && m10 <= 4 && (m100 < 12 || m100 > 14)) return few;
  return many;
}

const EN: Record<string, string> = {
  "Предложение отправлено: {who}": "Offer sent: {who}",
  "Отпустите, чтобы выдать в «{room}»": "Release to hand out in “{room}”",
  "Отпустите, чтобы отправить: {who}": "Release to send to: {who}",
  "Вы в комнате «{room}»": "You are in “{room}”",
  "{who} отправляет файл": "{who} is sending a file",
  "Б": "B",
  "Ответ на «{name}»": "Answer to “{name}”",
  "Отправлено предложение: {who} увидит его на экране": "Offer sent: {who} will see it on screen",
  "Нажмите, чтобы скопировать": "Click to copy",
  "Пригласить {who}": "Invite {who}",
  "свободно слотов: {n}": "free slots: {n}",
  "Сборка выдана; {n} не в сети — получат, когда подключатся": "Build handed out; {n} offline will get it when they connect",
  "Сборка предложена {n} участникам": "Build offered to {n} members",
  "В комнате {joined}, приглашено {invited}, слотов {slots}. Нажмите, чтобы изменить число слотов":
    "{joined} in the room, {invited} invited, {slots} slots. Click to change the number of slots",
  "{n} выбранных участников": "{n} selected members are",
  "Выдать всем ({n})": "Hand out to all ({n})",
  "Выдать: {who}": "Hand out to {who}",
  "Выдать {n} участникам": "Hand out to {n} members",
  "Пригласить в «{room}»": "Invite to “{room}”",
  "Все": "All",
  "Без ответа": "No answer",
  "Комнаты": "Rooms",
  "· {n} ждут ответа": "· {n} waiting for an answer",
  "Заявки": "Requests",
  "Избранное": "Favourites",
  "Другие": "Others",
  "{who} теперь в избранном": "{who} is now in favourites",
  ", от них {p}%": ", {p}% from them",
  "с": "s",
  "мин": "min",
  "ч": "h",
  "Язык": "Language",
  "Тема": "Theme",
  "Как в системе": "System",
  "Светлая": "Light",
  "Тёмная": "Dark",
  "Как это работает": "How it works",
  "Понятно": "Got it",
  "Вас пригласили тестировать?": "Invited to test?",
  "1. Отправьте свой ID тому, кто раздаёт сборки (кнопка «Мой ID» или QR).": "1. Send your ID to whoever hands out builds (“My ID” button or QR).",
  "2. Примите заявку в избранное и приглашение в комнату.": "2. Accept the favourites request and the room invitation.",
  "3. Сборки придут сами — нажмите «Скачать».": "3. Builds arrive on their own — press “Download”.",
  "4. Проверьте и нажмите «Ответить»: работает, есть проблемы или заметка, можно с логами.": "4. Test it and press “Answer”: works, has problems or a note, logs optional.",
  "Раздаёте сборки?": "Handing out builds?",
  "Создайте комнату, пригласите людей из избранного и выдавайте сборки — каждому свою или одну всем. Ответы соберутся в карточке раздачи.":
    "Create a room, invite people from favourites and hand out builds — one each or the same to all. Answers gather in the hand-out card.",
  "· в сети": "· online",
  "· участников:": "· members:",
  "Копировать": "Copy",
  "Ответы в файл:": "Answers to file:",
  "Папка": "Folder",
  "Пригласить": "Invite",
  "Пригласить из избранного": "Invite from favourites",
  "Приложить логи, скриншоты": "Attach logs, screenshots",
  "Скачать": "Download",
  "Совпадает": "It matches",
  "Создать комнату": "Create room",
  "Удалить": "Delete",
  "Файлы": "Files",
  "ждёт отправки": "waiting to be sent",
  "из": "of",
  "не в сети — сборка уйдёт, как только они подключатся (GoGet у вас должен быть запущен).":
    "offline — the build leaves as soon as they connect (keep GoGet running).",
  "не осталось": "none left",
  "не получили": "did not get it",
  "получили": "received",
  "рой": "swarm",
  "), сделать нельзя.": "), so it cannot be lower.",
  ". Добавьте людей через поле «ID — заявка в избранное» слева: после взаимного согласия их можно приглашать.":
    ". Add people with the “ID — favourites request” field on the left: once both agree, you can invite them.",
  ". Пригласите людей из избранного — они получат приглашение и сами решат, вступать ли.":
    ". Invite people from your favourites — they get an invitation and decide whether to join.",
  "/с": "/s",
  "GoGet — это не Tor: от провайдера и спецслужб он не прячет сам факт соединения.":
    "GoGet is not Tor: it does not hide the fact of a connection from your ISP or anyone watching the network.",
  "ID скопирован": "ID copied",
  "ID скопирован — отправьте его тому, кого хотите добавить": "ID copied — send it to the person you want to add",
  "ID собеседника скопирован": "Peer ID copied",
  "ID человека, которому отправить заявку в избранное": "ID of the person to send a favourites request to",
  "ID — заявка в избранное": "ID — favourites request",
  "ID — заявка в избранное  (Ctrl+K)": "ID — favourites request  (Ctrl+K)",
  "QR-код с вашим ID": "QR code with your ID",
  "· рой:": "· swarm:",
  "» исчезнет у всех участников. Уже скачанные файлы останутся у них на устройствах.":
    "” disappears for all members. Files they already downloaded stay on their devices.",
  "Адрес обновлений": "Update URL",
  "В избранное": "To favourites",
  "В избранном никого": "No favourites yet",
  "В комнате / слотов": "In the room / slots",
  "В комнате владелец выдаёт сборки, а участники перераздают их друг другу, чтобы всем скачалось быстрее.":
    "In a room the owner hands out builds and members pass them on to each other so everyone gets them faster.",
  "В комнате владелец выдаёт сборки, а участники перераздают их друг другу. Ваше имя видят владелец и участники, с которыми вы обмениваетесь кусками.":
    "In a room the owner hands out builds and members pass them on to each other. Your name is visible to the owner and to members you exchange pieces with.",
  "В комнате пока никого. Слотов:": "Nobody in the room yet. Slots:",
  "В комнату": "To room",
  "В локальной сети GoGet объявляет свой ID через mDNS, чтобы соседи находили вас без интернета.":
    "On the local network GoGet announces its ID via mDNS so nearby devices find you without internet.",
  "В этой комнате сборки ещё не выдавались": "No builds handed out in this room yet",
  "Версия (например 1.4.2)": "Version (e.g. 1.4.2)",
  "Версия сборки": "Build version",
  "Видно собеседнику при подключении": "Shown to peers when you connect",
  "Владелец ещё не выдал сборок в этой комнате": "The owner has not handed out builds in this room yet",
  "Вложение к ответу на сборку": "Attachment to an answer",
  "Вложения уйдут отдельной передачей — отправитель должен быть в сети.":
    "Attachments go as a separate transfer — the sender has to be online.",
  "Все слоты заняты": "All slots are taken",
  "Встреча 1P21P": "1-to-1 meeting",
  "Встреча завершится, человек исчезнет из вашего списка, отметка «проверен» сбросится. Чтобы снова встречаться, понадобится новая заявка. Скачанные файлы останутся.":
    "The meeting ends, the person disappears from your list and the “verified” mark is reset. Meeting again needs a new request. Downloaded files stay.",
  "Вступить": "Join",
  "Вы владелец · сборки участники перераздают друг другу": "You own it · members pass builds on to each other",
  "Выберите папку для отправки": "Choose a folder to send",
  "Выберите файлы": "Choose files",
  "Выберите файлы для отправки": "Choose files to send",
  "Выбрать всех": "Select all",
  "Выгнать из комнаты": "Remove from room",
  "Выданные сборки": "Handed-out builds",
  "Выдать сборку · выбрано": "Hand out a build · selected",
  "ГБ": "GB",
  "Диагностика сохранена в папку загрузок": "Diagnostics saved to the downloads folder",
  "Добро пожаловать в GoGet": "Welcome to GoGet",
  "Если код не совпадает — отключитесь и получите ID заново по надёжному каналу.":
    "If the code does not match, disconnect and get the ID again over a trusted channel.",
  "Есть проблемы": "Has problems",
  "Завершить встречу": "End meeting",
  "Закрыть": "Close",
  "Заметка": "Note",
  "Запрос на подключение": "Connection request",
  "Защищённая передача сборок": "Secure build delivery",
  "Заявка в избранное": "Favourites request",
  "Заявка в избранное отправлена": "Favourites request sent",
  "Заявка в избранное отправлена — ждём ответа": "Favourites request sent — waiting for an answer",
  "Заявка в избранное отправлена. Когда её примут, можно будет позвать на встречу или пригласить в комнату.":
    "Favourites request sent. Once accepted you can start a meeting or invite them to a room.",
  "Заявка на встречу": "Meeting request",
  "Заявка на встречу 1P21P": "1-to-1 meeting request",
  "Заявка на встречу отправлена": "Meeting request sent",
  "Из избранного · выбрано": "From favourites · selected",
  "Из избранного позовите на встречу 1P21P (чат и файлы один на один) или пригласите в свою комнату.":
    "From favourites, start a 1-to-1 meeting (chat and files) or invite someone to your room.",
  "Изменить ответ": "Change answer",
  "Имя собеседника": "Peer name",
  "КБ": "KB",
  "Как вас представить собеседникам? Имя видят только те, с кем вы соединяетесь. Ключ уже создан и сохранён в защищённом хранилище.":
    "What name should peers see? Only people you connect with see it. Your key is already created and stored in the secure vault.",
  "Канал уже зашифрован. Проверка гарантирует, что ID не подменили при пересылке. Сравните код с тем, что видит собеседник, голосом или по видео.":
    "The channel is already encrypted. Verifying makes sure the ID was not swapped in transit. Compare the code with your peer by voice or video.",
  "Когда заявку примут, вы окажетесь в избранном друг у друга.": "Once accepted, you will be in each other's favourites.",
  "Комментарий (необязательно)": "Comment (optional)",
  "Комната «": "Room “",
  "Комната создана — пригласите людей из избранного": "Room created — invite people from your favourites",
  "Комната удалена": "Room deleted",
  "Кто вступит в комнату позже, сразу получит последнюю выданную здесь сборку":
    "Whoever joins later immediately gets the latest build handed out here",
  "Личная встреча 1P21P: чат и файлы один на один. Собеседник получит заявку.":
    "Private 1-to-1 meeting: chat and files. Your peer gets a request.",
  "МБ": "MB",
  "Максимум участников (слотов)": "Maximum members (slots)",
  "Манифест подписан отправителем, хеши проверены": "Manifest signed by the sender, hashes verified",
  "Меньше, чем уже приглашено и вступило (": "Not less than already invited and joined (",
  "Мой ID": "My ID",
  "Моё имя": "My name",
  "На встрече сверьте 4 эмодзи голосом и перетащите сборку в окно.":
    "In the meeting, compare the 4 emoji by voice and drop the build into the window.",
  "Нажмите «Встреча 1P21P», чтобы позвать на личную встречу: чат и файлы один на один. Или пригласите в свою комнату.":
    "Press “1-to-1 meeting” for a private meeting with chat and files, or invite them to your room.",
  "Назад": "Back",
  "Название": "Name",
  "Название комнаты": "Room name",
  "Например: QA сборка 1.4": "For example: QA build 1.4",
  "Настройки": "Settings",
  "Начать встречу": "Start meeting",
  "Не совпадает": "Does not match",
  "Не удалось запустить сетевой модуль": "Could not start networking",
  "Неизвестный узел": "Unknown peer",
  "Нет соединения": "Not connected",
  "Ни регистрации, ни аккаунтов: вы — это ключ на этом устройстве. Имя видят только те, с кем вы соединились.":
    "No sign-up, no accounts: you are a key on this device. Only people you connect with see your name.",
  "Новая комната": "New room",
  "Новым участникам — последнюю сборку": "Give newcomers the latest build",
  "Новым участникам — последнюю сборку автоматически": "Give newcomers the latest build automatically",
  "Обновить ответ": "Update answer",
  "Один выбранный участник": "One selected member is",
  "Ответ отправлен": "Answer sent",
  "Ответ отправлен, вложения ждут подтверждения получателя": "Answer sent, attachments wait for the recipient to accept",
  "Ответ сохранён и уйдёт, когда отправитель будет в сети": "Answer saved; it is sent when the sender is online",
  "Ответить": "Answer",
  "Отклонить": "Decline",
  "Отклонить заявку": "Decline request",
  "Открытых встреч / максимум": "Open meetings / maximum",
  "Открыть": "Open",
  "Отмена": "Cancel",
  "Отменить": "Cancel",
  "Отметьте участников": "Select members",
  "Отправитель сейчас не в сети. Ответ уйдёт автоматически при следующем подключении":
    "The sender is offline. The answer is sent automatically on the next connection",
  "Отправить заявку в избранное": "Send favourites request",
  "Отправить ответ": "Send answer",
  "Отправить результат проверки этой сборки": "Send the test result for this build",
  "Отправьте свой ID другу или вставьте его ID в поле слева — ему придёт заявка в избранное.":
    "Send your ID to a friend or paste theirs into the field on the left — they get a favourites request.",
  "Отчёт для задачи или чата": "Report for a ticket or chat",
  "Отчёт для разработчика: версии, режим сети, счётчики и журнал. Без ключей, имён и файлов; ID сокращены":
    "Report for the developer: versions, network mode, counters and log. No keys, names or files; IDs shortened",
  "Очистить": "Clear",
  "Очистить завершённые": "Clear finished",
  "Ошибка интерфейса": "Interface error",
  "Папка для входящих": "Incoming folder",
  "Передач пока нет. Выберите файлы — собеседник подтвердит скачивание.":
    "No transfers yet. Choose files — your peer confirms the download.",
  "Переименовать": "Rename",
  "Переименовать комнату": "Rename room",
  "Подключиться": "Connect",
  "Подпись не совпала — передача отклонена": "Signature mismatch — transfer rejected",
  "Поиск": "Search",
  "Поиск в избранном": "Search favourites",
  "Пока пусто. Отправьте свой ID другу или вставьте его ID выше — после взаимного согласия вы окажетесь друг у друга в избранном.":
    "Empty so far. Send your ID to a friend or paste theirs above — once both agree, you are in each other's favourites.",
  "Показать QR-код": "Show QR code",
  "Показать в папке": "Show in folder",
  "Получили, но ещё не ответили": "Received but not answered yet",
  "Пригласить снова": "Invite again",
  "Приглашать можно только людей из избранного. Сборку, выданную в комнате, участники перераздают друг другу — вам не придётся отдавать её каждому целиком.":
    "Only people from favourites can be invited. Members pass a build on to each other — you don't have to upload it to everyone in full.",
  "Приглашение в комнату": "Room invitation",
  "Приглашение отправлено": "Invitation sent",
  "Приглашения отправлены": "Invitations sent",
  "Принимайте, только если ждёте этого человека. Сверьте ID с тем, что он вам прислал.":
    "Accept only if you expect this person. Check the ID against the one they sent you.",
  "Принять": "Accept",
  "Принять заявку": "Accept request",
  "Проверить": "Verify",
  "Проверить обновления": "Check for updates",
  "Проверка собеседника": "Verify peer",
  "Проверьте сборку и нажмите «Ответить» — владелец увидит результат у себя.":
    "Test the build and press “Answer” — the owner sees the result.",
  "Продолжить": "Continue",
  "Прямое P2P-соединение": "Direct P2P connection",
  "Пусто — бесплатные публичные релеи iroh. Можно несколько через запятую: если один недоступен, работает другой. Нужен перезапуск. См. docs/RELAY.md":
    "Empty = free public iroh relays. Several can be given, comma-separated: if one is down another is used. Needs a restart. See docs/RELAY.md",
  "Работает": "Works",
  "Результат": "Result",
  "Релей видит ваш IP и ID ключа (но не данные). Публичный DNS iroh хранит, через какой релей вас искать. Свой релей убирает третью сторону.":
    "The relay sees your IP and key ID (not the data). Public iroh DNS stores which relay to find you through. Your own relay removes the third party.",
  "Сборка из комнаты: куски приходят и от владельца, и от других участников, а вы раздаёте им то, что уже скачали":
    "Room build: pieces come from the owner and other members, and you share what you already have",
  "Сборка предложена участнику": "Build offered to the member",
  "Сверить →": "Verify →",
  "Сверьте код с собеседником:": "Compare the code with your peer:",
  "Свои релеи": "Own relays",
  "Сканировать QR-код": "Scan QR code",
  "Скопировать полный ID": "Copy full ID",
  "Слоты": "Slots",
  "Слоты в комнате": "Room slots",
  "Слоты числом": "Slots as a number",
  "Собеседник": "Peer",
  "Собеседник отмечен как проверенный": "Peer marked as verified",
  "Собеседник при прямом соединении видит ваш IP-адрес. Включите «Только через релей», чтобы он видел только релей.":
    "With a direct connection your peer sees your IP address. Turn on “Relay only” so they see only the relay.",
  "Собеседники видят адрес релея, а не ваш. Данные по-прежнему шифруются из конца в конец, но скорость ниже, а поиск в локальной сети выключается. Нужен перезапуск.":
    "Peers see the relay's address, not yours. Data is still end-to-end encrypted, but slower, and local network discovery is off. Needs a restart.",
  "Содержимое файлов, чат и ответы шифруются из конца в конец (QUIC + TLS 1.3). Релей их прочитать не может.":
    "File contents, chat and answers are end-to-end encrypted (QUIC + TLS 1.3). The relay cannot read them.",
  "Создать": "Create",
  "Сообщение": "Message",
  "Сообщение…": "Message…",
  "Сообщения не сохраняются после закрытия программы": "Messages are not kept after the app closes",
  "Сохранено": "Saved",
  "Сохранить": "Save",
  "Сохранить диагностику": "Save diagnostics",
  "ТБ": "TB",
  "Таблица для Excel / Google Таблиц": "Table for Excel / Google Sheets",
  "Теперь в избранном": "Now in favourites",
  "Тестировщик": "Tester",
  "Только через релей — скрыть мой IP": "Relay only — hide my IP",
  "Убрать": "Remove",
  "Убрать из списка": "Remove from list",
  "Удалить из избранного": "Remove from favourites",
  "Удалить из избранного?": "Remove from favourites?",
  "Удалить комнату": "Delete room",
  "Удалить комнату?": "Delete room?",
  "Удалить?": "Delete?",
  "Установить": "Install",
  "Участники ·": "Members ·",
  "Участники получают куски сборки и друг от друга; первым в очереди достаётся больше вашей скорости":
    "Members also get pieces from each other; the first in the queue get more of your bandwidth",
  "Свой файл latest.json. Пусто — релизы GoGet на GitHub.": "Your own latest.json. Empty = GoGet releases on GitHub.",
  "Проверять обновления при запуске": "Check for updates at start",
  "Один запрос к GitHub (видит ваш IP). Устанавливаются только файлы с подписью разработчика.":
    "One request to GitHub (it sees your IP). Only files signed by the developer are installed.",
  "Скачать и установить {v}": "Download and install {v}",
  "Установить {v} и перезапустить": "Install {v} and restart",
  "Доступна версия {v}": "Version {v} is available",
  "Позже": "Later",
  "Скрытный режим": "Stealth mode",
  "Для сетей с DPI — «Скрытный режим» и прокси: снаружи виден только HTTPS к релею или к прокси. Объём передач всё равно виден.":
    "For networks with DPI: stealth mode and a proxy — from outside only HTTPS to the relay or the proxy is visible. Transfer volume is still visible.",
  "Для сетей с DPI: только релей, без объявлений в локальной сети и без открытых DNS-запросов о собеседниках. Снаружи виден только HTTPS к релею. Лучше вместе с прокси и своим релеем. Нужен перезапуск.":
    "For networks with DPI: relay only, no LAN announcements and no plain DNS lookups of peers. From outside it is just HTTPS to the relay. Best with a proxy and your own relay. Restart required.",
  "Прокси": "Proxy",
  "HTTP-прокси для соединения с релеем: Xray, sing-box, v2rayN (HTTP-вход) или Tor (HTTPTunnelPort). SOCKS не поддерживается. Прямые соединения через прокси не идут — включите «Только через релей» или скрытный режим. Нужен перезапуск.":
    "HTTP proxy for the relay connection: Xray, sing-box, v2rayN (HTTP inbound) or Tor (HTTPTunnelPort). SOCKS is not supported. Direct connections do not use the proxy — turn on “Relay only” or stealth mode. Restart required.",
  "Использовать настроенный прокси для загрузки обновлений": "Use the configured proxy to download updates",
  "Проверка версии и скачивание установщика пойдут через прокси, а не напрямую к GitHub.":
    "The version check and the installer download go through the proxy instead of straight to GitHub.",
  "Обновить": "Update",
  "Файл получен": "File received",
  "Файлы идут напрямую между устройствами, шифруются (QUIC + TLS 1.3), подписываются ключом отправителя и сверяются по BLAKE3.":
    "Files go directly between devices, encrypted (QUIC + TLS 1.3), signed by the sender's key and checked with BLAKE3.",
  "Файлы никогда не открываются сами — только по кнопке «Открыть»": "Files never open by themselves — only with “Open”",
  "Файлы получают пометку «из интернета» и никогда не открываются сами":
    "Files are marked as “from the internet” and never open by themselves",
  "Фильтр по ответам": "Filter by answer",
  "Чат": "Chat",
  "Человек из вашего избранного зовёт на личную встречу: чат и файлы один на один.":
    "Someone from your favourites invites you to a 1-to-1 meeting: chat and files.",
  "Через релей: он видит только зашифрованный трафик": "Via relay: it sees only encrypted traffic",
  "Число слотов изменено": "Slots changed",
  "Что видят другие": "What others can see",
  "Что не так: шаги, ожидание, результат, устройство…": "What's wrong: steps, expected, actual, device…",
  "Что тестировать": "What to test",
  "Что тестировать, что изменилось (необязательно)": "What to test, what changed (optional)",
  "Этот человек не в избранном. Отправьте заявку, чтобы встречаться и приглашать его в комнаты.":
    "This person is not in your favourites. Send a request to meet and invite them to rooms.",
  "без ответа": "no answer",
  "в комнате": "in the room",
  "в очереди": "queued",
  "в сети": "online",
  "ваш ответ": "your answer",
  "версия": "version",
  "владелец": "owner",
  "владелец:": "owner:",
  "вложение ждёт": "attachment waiting",
  "вложений ждут": "attachments waiting",
  "вложения ждут": "attachments waiting",
  "всем": "all",
  "встреча идёт": "in a meeting",
  "готово": "done",
  "есть проблемы": "has problems",
  "ждёт появления в сети": "waits until they are online",
  "ждёт согласия": "waiting for consent",
  "заявка отправлена": "request sent",
  "зовёт на встречу": "invites to a meeting",
  "или перетащите в окно · Ctrl+O": "or drop into the window · Ctrl+O",
  "напрямую": "direct",
  "неизвестная ОС": "unknown OS",
  "ответ": "answer",
  "отклонено": "declined",
  "отклонил": "declined",
  "отменено": "cancelled",
  "ошибка": "error",
  "ошибка подключения": "connection error",
  "передача": "transferring",
  "по людям": "per person",
  "подключение…": "connecting…",
  "подробнее": "details",
  "поиск сети…": "looking for network…",
  "показать полностью": "show all",
  "приглашает": "invites",
  "приглашает вас в комнату": "invites you to a room",
  "приглашён": "invited",
  "проверен": "verified",
  "проверка": "verifying",
  "работает": "works",
  "свернуть": "collapse",
  "свободно слотов:": "free slots:",
  "скрыть": "hide",
  "собеседник не в сети": "peer is offline",
  "собеседнику": "the peer",
  "соединение…": "connecting…",
  "считаю хеши": "hashing",
  "уже в комнате": "already in the room",
  "уже приглашён": "already invited",
  "устанавливаем защищённое соединение…": "establishing a secure connection…",
  "установлена последняя версия": "you have the latest version",
  "участник ·": "member ·",
  "участника": "members",
  "участников": "members",
  "участник": "member",
  "файл": "file",
  "файла": "files",
  "файлов": "files",
  "хочет в избранное": "wants to be favourites",
  "хочет отправить вам": "wants to send you",
  "через релей": "via relay",
  "что тестировать — полностью": "what to test — show all",
  "шаблон отчёта": "report template",
};
