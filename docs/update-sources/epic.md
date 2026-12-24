# Epic Games Store: идентичность Windows-артефакта

Refs #25. Состояние на 2026-12-24 UTC. Авторизация и рабочий реестр
не менялись, обращений к OAuth/asset API и манифестам в этой итерации не было.

## Проверка существующего Fortnite

Реестровый объект `epic:fortnite`: Drova
`d5f88d94-87d5-11e7-bb31-000000003778`, `requiredAccount=Epic Games`.
Источник и область допуска уже заданы в
[platform-updates.md](../../specs/v2/platform-updates.md) и
[update-source-admission.md](../../specs/v2/update-source-admission.md):
namespace `fn`, catalogItemId `4fe75bbc5a674f4f9b356b5c90567da5`,
appName `Fortnite`, платформа Windows, стабильный Live. Выбирается
единственная запись `Fortnite / Live-Windows` с булевым
`isPreloaded=false`; отпечаток — `buildVersion:hash` (40 hex).
Манифесты не используются для сравнения и не загружаются.

Исторический замер от 15 октября 2026 подтверждён существующей
[обезличенной фикстурой](../../specs/v2/fixtures/platforms/epic.json):
`++Fortnite+Release-42.40-CL-59086525-Windows`,
`a7fefb939953fdaf91f546655a33e1233705cb85`. Это не замер непосредственно
перед декабрьским выпуском.

[Официальный статус v44.10](https://status.epicgames.com/incidents/c3k5xm2ktddk)
подтверждает окончание работ 17 декабря в 10:47 UTC.
[Заметки разработчиков v44.10](https://communities.epicgames.com/thread/v44-10-fortnite-battle-royale-update-notes/cnLF)
связывают выпуск с Winterfest; упомянутая там отдельная активация контента
24 декабря не доказывает ещё одну смену сборки.

[Сообщение на форуме UEFN](https://forums.unrealengine.com/t/uefn-44-10-failed-to-open-descriptor-file-fortnitegame-uproject-despite-reinstall/2885897)
от 21 декабря содержит кандидат строки `++Fortnite+Release-44.10-CL-61568780-Windows`.
Это пользовательское наблюдение, не две официальные записи игрового asset;
хеш и точная пара before/after не установлены. Автор различает UEFN
(`Fortnite_Studio` в установочной записи) и работающее Fortnite.
[Официальная инструкция](https://dev.epicgames.com/documentation/en-us/fortnite/install-and-launch-fortnite-creative-and-unreal-editor-for-fortnite)
подтверждает отдельную установку редактора. [Некоторые ярлыки Fortnite](https://www.epicgames.com/help/c-34254770/c-33726977/a14971121)
наоборот используют общий установленный клиент. Ни ярлык,
ни версия редактора не доказывают отдельный игровой Windows-артефакт.

В этой итерации подтверждена публикация по официальному сообщению, но не
наблюдался точный переход отпечатка. Для повторной проверки требуется
разрешённое чтение того же уже допущенного asset без изменения учётных
данных. Не подставлять издательскую метку v44.10 вместо полного
`buildVersion:hash`, не использовать редактор, preload или иной канал.

Офлайн-проверка существующего декодера (синтетические game/editor/preload
элементы, без сети и рабочих БД):

```sh
cargo test --locked --manifest-path rust-watcher/Cargo.toml epic::tests
```

Смешанный набор должен вернуть только опубликованный игровой Windows-asset,
даже если редактор имеет ту же отображаемую версию и иной хеш; изменение
редактора либо предзагрузки не меняет отпечаток игры. Editor-only,
preload-only и две записи с точным Live-Windows не принимаются.

## Каталог: два чтения 2026-12-24

Публичный `GET https://services.drova.io/product-manager/product/listfull2`:
03:49:29–33 и 03:49:34–37 UTC, оба HTTP200, отдельные запросы без локального
кеша, без авторизации и редиректов, лимит 2 МиБ/20 секунд. Сверена
проекция по `productId` и `requiredAccount` с текущими реестрами:
1 000 записей, Steam 787, вне Steam 213, совпадений 18, не покрыто 195.
Числа совпадают с предыдущим срезом. Пара независимых проекций Epic
совпала: 89 разных UUID с точным аккаунтом `Epic Games`, один есть в
реестре (Fortnite), 88 пока не покрыты.

Ссылки на `www.epicgames.com` — 63 строки, на `store.epicgames.com` —
24, одна на `www.twinmotion.com`, одна без ссылки. Ни в одной из 89
строк не было параметров ссылки или явного поля кода из набора
`externalId/platformId/appId/productCode/launcherProductId/epicAppName/
epicNamespace/epicCatalogItemId/catalogItemId/namespace/artifactId/launcherId`.
Отсутствие полей описывает публичную проекцию, не доказательство отсутствия
кодов в самом лаунчере.

[Документация Epic о релизах](https://dev.epicgames.com/docs/epic-games-store/publishing-tools/publishing-process/release-management),
[артефактах](https://dev.epicgames.com/docs/epic-games-store/store-presence/manage-artifacts)
и [предложениях](https://dev.epicgames.com/docs/epic-games-store/store-presence/manage-offers)
разделяет offer, artifact и бинарный пакет, редакторы, платформы,
sandbox и опубликованный Live. Изменение страницы магазина не является
изменением конкретного бинарного пакета. Для каждой игры нужны проверенная
связь UUID с namespace/catalogItemId/appName и стабильный Windows Live
канал, затем два независимых чтения версии и хеша. Публичный источник
такой метки для остальных 88 строк пока не установлен.

### Неоднозначные и служебные строки

Две пары разных UUID используют одинаковый путь магазина:

- Metro Exodus `e0db18d0-78a4-48d2-9aa7-c6f7c55b2ebb` и Enhanced
  `1c60d5b2-4dff-41a7-9461-2e788ea040ef`:
  `/store/ru/product/metro-exodus/`. [4A Games](https://www.4a-games.com.mt/4a-dna/2021/2/3/deep-silver-and-4a-games-announce-metro-exodus-pc-enhanced-edition-and-reveal-more-details-for-playstation-5-and-xbox-series-xs-upgrade)
  и [Deep Silver](https://www.deepsilver.com/games/metro-exodus/news/metro-exodus-pc-enhanced-out-now)
  подтверждают отдельный продукт/элемент библиотеки EGS.
- Grand Theft Auto V Enhanced `ce62e253-392a-484e-bdb1-536f1475233c` и Legacy
  `c857c1c2-84ea-416c-8640-ab7712f19b59`:
  `/store/ru/p/grand-theft-auto-v`. [Rockstar](https://www.rockstargames.com/newswire/article/7551a7k917554a/free-upgrade-for-grand-theft-auto-v-on-pc-now-available)
  подтверждает разные PC-версии, включая EGS. Не объединять пары по URL
  и не подменять сборкой Steam или Rockstar Launcher.

[Petit Planet](https://store.epicgames.com/p/petit-planet-5f821d)
(`63f01904-0808-4fc6-b6b6-60b5ae87de9f`, релиз EGS 04.12)
не является той же записью, что HoYoPlay
`47819193-0f70-4ec0-99e4-197de14931a0`. Для [Silver Palace](https://store.epicgames.com/p/silver-palace-9c18fb)
(`de2c8c1d-e792-4a61-9e40-9e2c281d6e2b`, релиз EGS 14.12)
также нужна связь с конкретной поставкой Epic, не только издателем Elementa.
Дата выхода в магазине подтверждает выпуск предложения, не стабильный
отпечаток артефакта.

[Twinmotion Cloud](https://dev.epicgames.com/documentation/twinmotion/an-overview-of-twinmotion-cloud)
(`4e9cd168-8e31-4c0c-b75a-947463160c5a`) — веб-сервис просмотра
и обмена презентациями; запись не идентифицирует Windows-сборку Twinmotion.
[Unreal Tournament](https://www.epicgames.com/unrealtournament)
(`72f25c8c-2764-471b-8021-8f2849e26a34`) больше не разрабатывается Epic,
часть старых версий поддерживает сообщество; не подставлять сборку иной
версии. [Epic объявила](https://www.epicgames.com/site/news/epic-is-turning-off-online-services-and-servers-for-some-older-games)
закрытие Unreal Tournament (Alpha) 24.01.2023.
[Second Extinction](https://www.secondextinctiongame.com/news/a-final-update-on-second-extinction/)
(`4d3d7f06-b7b4-4f9b-baa4-e29dff9b2b61`) — объявлено прекращение разработки
до стабильного 1.0; [магазин подтверждает снятие с продажи](https://store.epicgames.com/p/second-extinction?lang=en-US).
[Scavengers](https://steamcommunity.com/app/1183940/)
(`4416b493-41ea-43cc-abe9-8144d107705f`) — на публичной странице игры сохранено
объявление о закрытии серверов 16.12.2022. Эти исторические сведения
не являются проверкой сегодняшней доступности серверов и не меняют счётчик
строк каталога. The Escapists 2 (`9ed4d0f6-c66d-4f73-8bcb-146859318203`)
не имеет ссылки в текущей проекции.

### Очередь по точным UUID

Все строки имеют аккаунт `Epic Games`. Это проекция публичного каталога,
не сырой ответ: только UUID, отображаемое название и результат первичной
классификации. По остальным строкам ссылка магазина не подтверждает
артефакт; это открытая очередь, не 77 индивидуально проверенных сборок.

| UUID | Название | Результат |
| --- | --- | --- |
| `af0374aa-a6fb-461d-aebb-cec80d1addd0` | 20XX (Epic Games) | Артефакт не установлен |
| `41e8d15f-0c0c-461d-b4ec-24b104480bbb` | A Plague Tale: Innocence (Epic Games) | Артефакт не установлен |
| `67ef92ac-c6df-44bf-a6ab-e1387f24aa8a` | Alan Wake (Epic Games) | Артефакт не установлен |
| `b5255ba5-5b40-4749-a4d4-4cbda5093884` | Alan Wake 2 | Артефакт не установлен |
| `da2950b6-5f47-413c-8fb7-4eb987f8ff0a` | Alien Isolation (Epic Games) | Артефакт не установлен |
| `9774ee04-ed85-4924-916b-288edd387de8` | Automachef (Epic Games) | Артефакт не установлен |
| `7961ee4b-5298-4946-8c84-6bb3479859d2` | Beyond Blue (Epic Games) | Артефакт не установлен |
| `c268f504-1c6d-4ebd-8197-878378b831a9` | Blair Witch (Epic Games) | Артефакт не установлен |
| `c144415e-a9b8-4311-b1e8-8d25e453859a` | Borderlands 2 (Epic Games) | Артефакт не установлен |
| `6d3dbbb1-f093-4003-9487-e921b0dcf607` | Borderlands 3 (Epic Games) | Артефакт не установлен |
| `d3eedb65-6c7e-4d50-8468-c17ba43a7567` | Breathedge (Epic Games) | Артефакт не установлен |
| `bc3056e1-3e66-497f-bf7f-19c85f2cc052` | Cave Story+ (Epic Games) | Артефакт не установлен |
| `5e3a691d-9532-40ed-b895-328264cfaebb` | Chess Ultra (Epic Games) | Артефакт не установлен |
| `ef9983af-9dae-4829-9794-cad39b52e8c8` | City of Brass | Артефакт не установлен |
| `18ca60bd-7c6c-4963-b272-2a8757e805cc` | Close to the Sun (Epic Games) | Артефакт не установлен |
| `202f0d32-c099-4892-af9d-14bbf025bc34` | Conarium | Артефакт не установлен |
| `0820794e-aca1-4b0a-a270-fef9ecf1f594` | Control (Epic Games) | Артефакт не установлен |
| `bf6f6ebd-8902-4bd7-8d61-32046be15516` | Creature in the Well (Epic Games) | Артефакт не установлен |
| `23a66630-f388-47bb-92c0-af3a8cba53a0` | Crying Suns (Epic Games) | Артефакт не установлен |
| `a8d05bc2-ecdd-435c-aa4a-021067876e15` | Cyberpunk 2077 (Epic Games) | Артефакт не установлен |
| `7f8bee2a-39c9-48bf-8095-649b928f4413` | Dead by Daylight (Epic Games) | Артефакт не установлен |
| `2ac39ef7-e39d-4e47-ac67-b7bef2e6a37c` | DEATH STRANDING (Epic Games) | Артефакт не установлен |
| `187b1da5-1baf-4d59-a504-b803349c4962` | DEATH STRANDING DIRECTOR'S CUT (Epic Games) | Артефакт не установлен |
| `8fe8d2a0-d3af-46b2-bea2-7df297fe37e3` | Defense Grid: The Awakening (Epic Games) | Артефакт не установлен |
| `5d2874a3-f57c-46d1-820e-2bdc59e802e4` | Dungeons 3 (Epic Games) | Артефакт не установлен |
| `4f8a8f51-9727-4381-9537-bd889479683f` | Dying Light: Enhanced Edition (Epic Games) | Артефакт не установлен |
| `9b70cc44-13b1-4946-9ccb-fbba3a3e54bc` | Enter the Gungeon (Epic Games) | Артефакт не установлен |
| `0c8b0314-1076-440d-afed-829578119fc1` | Evil Dead: The Game (Epic Games) | Артефакт не установлен |
| `537ec363-3859-4673-8c19-f88ca9a5e40c` | Fall Guys (Epic Games) | Артефакт не установлен |
| `6a814f2b-2536-42a2-881b-05d40697a30a` | Farming Simulator 2019 | Артефакт не установлен |
| `887fba2b-693a-4da6-9336-deefe3a24cfe` | For The King (Epic Games) | Артефакт не установлен |
| `d5f88d94-87d5-11e7-bb31-000000003778` | Fortnite | Существующий объект; переход не подтверждён |
| `36ae2740-a1fd-4be4-bbd0-6ef699c940b1` | Frostpunk (Epic Games) | Артефакт не установлен |
| `666e57b3-cb53-482f-b135-5fff10ccbe4c` | Galactic Civilizations III (Epic Games) | Артефакт не установлен |
| `074fbd30-3fe7-436a-b402-cfa9134ed15b` | GNOG | Артефакт не установлен |
| `e2047923-001d-48a7-82e8-7fe45983f370` | Godfall Challenger Edition (Epic Games) | Артефакт не установлен |
| `e2f50d3e-4e11-42ea-8c47-428c8af0faad` | Godlike Burger | Артефакт не установлен |
| `ce62e253-392a-484e-bdb1-536f1475233c` | Grand Theft Auto V Enhanced (Epic Games) | Разные издания |
| `c857c1c2-84ea-416c-8640-ab7712f19b59` | Grand Theft Auto V Legacy (Epic Games) | Разные издания |
| `2b08436c-a55f-450d-8e2d-45b8ad8ec254` | Halcyon 6: Lightspeed Edition (Epic Games) | Артефакт не установлен |
| `9a6e5594-37a2-4313-93f9-80e885adfd82` | Hell Let Loose (Epic Games) | Артефакт не установлен |
| `adcd7635-44a8-4595-8bb0-176404aca47e` | HITMAN 3 (Epic Games) | Артефакт не установлен |
| `2c5a3c57-57d1-4e25-b342-a3ea8ad73c11` | Inside (Epic Games) | Артефакт не установлен |
| `cc2e6621-3132-459c-8382-1f80c5869c2b` | Killing Floor 2 (Epic Games) | Артефакт не установлен |
| `79d9ec6a-0277-46a3-a1d6-3f7b6d3fdf0c` | Loop Hero (Epic Games) | Артефакт не установлен |
| `4d74c94f-ec88-4a21-9c3c-4dbfa6bcef00` | Marvel's Guardians of the Galaxy | Артефакт не установлен |
| `e0db18d0-78a4-48d2-9aa7-c6f7c55b2ebb` | Metro Exodus (Epic Games) | Разные издания |
| `1c60d5b2-4dff-41a7-9461-2e788ea040ef` | Metro Exodus Enhanced Edition (Epic Games) | Разные издания |
| `40cf94c6-fbb8-4d69-a26e-c8ff80413fb3` | Metro: 2033 Redux (Epic Games) | Артефакт не установлен |
| `5111fb83-4b9d-4411-b07b-45e3419e735c` | Midnight Ghost Hunt (Epic Games) | Артефакт не установлен |
| `0ca6db8e-36b4-42fc-93c0-f04c1b22c517` | Mortal Shell (Epic Games) | Артефакт не установлен |
| `c546f5ca-1cd4-41da-a92a-bd8136f55235` | Moving Out (Epic Games) | Артефакт не установлен |
| `788eca40-81a4-49e5-9915-f38986e05170` | MudRunner (Epic Games) | Артефакт не установлен |
| `c311041d-4fa1-40d3-9030-3f2b1f306ac9` | Mutant Year Zero Road to Eden (Epic Games) | Артефакт не установлен |
| `a081b1de-a69a-4433-9c01-4820f88b1d0c` | NBA 2K21 (Epic Games) | Артефакт не установлен |
| `ef87c079-ad87-49f7-b068-8822ec9d1f1f` | Neon Abyss (Epic Games) | Артефакт не установлен |
| `491a381d-eafb-40ab-86b5-9630bea8ec99` | Overcooked! | Артефакт не установлен |
| `8c9121fb-86ca-45fe-a176-0a37ff61a88c` | Overcooked! 2 | Артефакт не установлен |
| `bb2cefee-35b6-4e5f-ae0d-cbe40e09ad31` | Pathfinder: Kingmaker - Enhanced Plus Edition (Epic Games) | Артефакт не установлен |
| `9981a900-f141-4847-b509-9ebf43d7f887` | PAYDAY 2 (Epic Games) | Артефакт не установлен |
| `b1d474de-3108-48aa-bccc-55917dcea32e` | PC Building Simulator (Epic Games) | Артефакт не установлен |
| `63f01904-0808-4fc6-b6b6-60b5ae87de9f` | Petit Planet (Epic Games) | Не смешивать поставки |
| `38d3e4e7-b98c-40b4-be92-5919288e5f53` | Poker Club (Epic Games) | Артефакт не установлен |
| `0d70de95-721e-4827-b8dd-2253f83af29e` | Prey (Epic Games) | Артефакт не установлен |
| `05d233e3-e770-475f-8166-10f9372494a3` | RAGE 2 (Epic Games) | Артефакт не установлен |
| `c8be4487-8ac1-453b-a160-3e290de5d173` | Red Dead Redemption 2 (Epic Games) | Артефакт не установлен |
| `acd658a8-6462-4c66-aa0a-1c04c436c4d9` | Relicta (Epic Games) | Артефакт не установлен |
| `d84cfa1f-2734-45e4-b1fa-3028ff945527` | Rise of the Tomb Raider: 20 Year Celebration (Epic Games) | Артефакт не установлен |
| `e11c0b04-871c-4b76-8dfe-e78ae51d60d3` | Rocket League (Epic Games) | Артефакт не установлен |
| `c4e71f2e-7481-4ee3-abc0-e76c77889c85` | RUINER (Epic Games) | Артефакт не установлен |
| `8bc7e86c-4aca-4885-8220-41378695dced` | Saints Row: The Third — Remastered | Артефакт не установлен |
| `3149907a-482b-47e6-80ca-db4f8bf633e4` | SAMURAI SHODOWN NEOGEO COLLECTION | Артефакт не установлен |
| `4416b493-41ea-43cc-abe9-8144d107705f` | Scavengers (Epic Games) | Объявлено закрытие |
| `4d3d7f06-b7b4-4f9b-baa4-e29dff9b2b61` | Second Extinction (Epic Games) | Разработка прекращена |
| `947790c6-ff96-4ca2-b3d2-037d9d5e46ab` | Shadow Tactics — Aiko's Choice (Epic Games) | Артефакт не установлен |
| `16d6ada3-622e-4242-86ae-a65aaf3cf1b5` | Sifu (Epic Games) | Артефакт не установлен |
| `de2c8c1d-e792-4a61-9e40-9e2c281d6e2b` | Silver Palace (Epic Games) | Не смешивать поставки |
| `d4185d46-9b6e-4b40-b74e-aa6a2d0e9531` | SnowRunner | Артефакт не установлен |
| `d8f4cff6-5120-4f8e-a7e8-dbfe1bf61180` | Stranded Deep (Epic Games) | Артефакт не установлен |
| `afb3996f-f168-4e75-97e9-fdec294e022e` | Surviving Mars (Epic Games) | Артефакт не установлен |
| `d0c178b8-bace-4cac-8e9b-a04c4f7b0bed` | Tacoma (Epic Games) | Артефакт не установлен |
| `9ed4d0f6-c66d-4f73-8bcb-146859318203` | The Escapists 2 | Нет ссылки магазина |
| `0fc42b2b-99f8-4300-b36d-03f112d74bc3` | The Long Dark (Epic Games) | Артефакт не установлен |
| `37b73b4c-be9e-469a-a6b2-aec56420b451` | The Pathless | Артефакт не установлен |
| `dbb0db64-5a0f-4d82-a723-ce1072aaec67` | theHunter: Call of the Wild (Epic Games) | Артефакт не установлен |
| `4e9cd168-8e31-4c0c-b75a-947463160c5a` | Twinmotion Cloud | Веб-сервис |
| `72f25c8c-2764-471b-8021-8f2849e26a34` | Unreal Tournament | Разработка прекращена |
| `7106db29-70d5-4561-afbd-c6e1dd187ff2` | World War Z | Артефакт не установлен |
| `1a853809-c3bb-48da-b19b-d6905639d0ce` | Yooka-Laylee and the Impossible Lair (Epic Games) | Артефакт не установлен |

Покрытие до/после: 18 совпадений вне Steam, 195 непокрытых строк; Epic
1/89, 88 без допуска. Продолжить исследование остальных площадок, не
меняя авторизацию Epic. Для повторной проверки снять только разрешённую
стабильную метку Windows, без учётных данных, манифестов или патчей.
