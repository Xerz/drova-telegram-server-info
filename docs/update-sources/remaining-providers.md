# Ubisoft, Rockstar и остальные группы · 39 строк каталога

Refs #25. Срез на 2026-12-24 UTC. Это журнал проверки идентичности и границ источников, а не новые адаптеры, подтверждение установки или изменение покрытия.

Два независимых чтения публичного каталога `GET https://services.drova.io/product-manager/product/listfull2` в 05:01:30.616–34.979 и 05:01:35.979–38.023 UTC (оба HTTP 200). Проекции 39 строк совпали: Ubisoft 26, Rockstar 3, без аккаунта 5 и по одной Elementa, Gaijin, LI Pass, Royal Quest, Wosb Launcher. Среди этих строк нет явных идентификаторов приложения/артефакта/продукта по ключам externalId, platformId, appId, applicationId, appName, productCode, launcherProductId, launcherId, gameId, gameCode, offerId, catalogItemId, namespace, artifactId. Сохранялись только публичные UUID, названия, аккаунт, хост/путь магазина; не сохранялись исходные ответы и параметры ссылок. Без авторизации, редиректов и загрузки пакетов; до 20 секунд и 2 МиБ на чтение.

Прежний согласованный полный срез: 1000 строк, 787 Steam, 213 вне Steam, 18 точных совпадений, 195 непокрытых. Ни одна из рассмотренных здесь строк не получает новый объект. Десктоп и неоднозначные строки остаются в знаменателе каталога. Подтверждение совпавших проекций — не подтверждение двух чтений нативных версий.

## Точные строки

Статусы описывают предел доказательства: `native_unverified` — стабильный нативный Windows-отпечаток не установлен, `*_unbound` — дополнительно не установлена указанная связь, `service_retired` — официально прекращена доступность игры, `online_only_retired` — только онлайн-функции сняты, `non_game_service` — не игра. Эти статусы не вносятся в реестр.

| Название | productId | requiredAccount | Хост | Результат |
| --- | --- | --- | --- | --- |
| Desktop | `9fd0eb43-b2bb-4ce3-93b8-9df63f209098` | — | store.steampowered.com | `non_game_service` |
| GTA5RP | `738bd5fa-53e6-48ff-bcf8-1fa8849fca87` | — | gta5rp.com | `project_published_native_unverified` |
| Metacity | `ed156ce7-b1c4-4817-998c-7c21039a0988` | — | — | `identity_unbound` |
| Minecraft | `a1489bb9-f20c-4076-929c-c725cf21e022` | — | www.minecraft.net | `edition_unbound` |
| Star Citizen | `e7394bf3-555c-4ae3-9951-491e8343fd17` | — | robertsspaceindustries.com | `live_client_unverified` |
| Silver Palace (Elementa) | `3ae7d8d4-9ff1-4c38-a8c8-923d05f58eb9` | Elementa | store.epicgames.com | `distribution_unbound` |
| Active Matter | `8a1286bb-583b-476e-89c7-2a3bcb9ae695` | Gaijin | activematter.game | `native_unverified` |
| Arena Breakout: Infinite (Launcher) | `39e835b0-44a1-4bc9-9fb5-98bad5fdc959` | LI Pass | www.arenabreakoutinfinite.com | `native_unverified` |
| Grand Theft Auto V Enhanced (Rockstar) | `e1b6f4f7-6cd0-4618-ac4e-64f37d43b49a` | Rockstar | www.rockstargames.com | `native_unverified` |
| Grand Theft Auto V Legacy (Rockstar) | `6fedfed7-4cbe-4cc1-a867-b93c80778d83` | Rockstar | www.rockstargames.com | `native_unverified` |
| Red Dead Redemption 2 (Rockstar) | `3b752460-0b76-48b9-af14-22d34e9b2b77` | Rockstar | — | `native_unverified` |
| Royal Quest | `4acf5e31-dedc-4644-9c5b-a6f842565e0f` | Royal Quest | www.royalquest.ru | `distribution_unbound` |
| Assassin's Creed Chronicles: China (Ubisoft) | `2119b569-d587-4734-8bf6-65807a598d2c` | Ubisoft | store.ubi.com | `native_unverified` |
| Assassin's Creed Odyssey (Ubisoft) | `ea88118f-8992-4fad-a96b-5d45c6c71231` | Ubisoft | www.ubisoft.com | `native_unverified` |
| Assassin's Creed Syndicate (Ubisoft) | `12e0ab23-533a-45f2-9a38-86a95a7d0d68` | Ubisoft | store.ubi.com | `native_unverified` |
| Assassin's Creed Unity (Ubisoft) | `d5f88d94-87d5-11e7-bb31-000000003595` | Ubisoft | store.ubi.com | `native_unverified` |
| Assassin’s Creed Origins (Ubisoft) | `51597a46-52bc-4d24-be9d-e5a73d1128d0` | Ubisoft | www.ubisoft.com | `native_unverified` |
| Assassin’s Creed Valhalla (Ubisoft) | `a050e9bc-daa1-4b13-ba0a-af966acd19f1` | Ubisoft | store.ubi.com | `native_unverified` |
| Far Cry 3 (Ubisoft) | `c62cdadb-de65-4ccb-9c43-c6205252d938` | Ubisoft | www.ubisoft.com | `online_only_retired` |
| Far Cry 5 (Ubisoft) | `71aaed7c-446f-4662-b892-cbb71b13b9c5` | Ubisoft | www.ubisoft.com | `native_unverified` |
| Far Cry 6 (Ubisoft) | `a913ec0b-f089-4abb-99d3-1a08dfba1a9f` | Ubisoft | farcry.com | `native_unverified` |
| For Honor (Ubisoft) | `83eb7d2a-9b31-4c9b-b917-d5a5c09ce677` | Ubisoft | store.ubi.com | `native_unverified` |
| Immortals Fenyx Rising (Ubisoft) | `b9e55b59-6311-42da-8fd2-430cfcf0a388` | Ubisoft | store.ubi.com | `native_unverified` |
| Riders Republic (Ubisoft) | `7afe2138-7bd8-4e20-ad88-225173a1c980` | Ubisoft | www.ubisoft.com | `native_unverified` |
| Starlink: Battle for Atlas (Ubisoft) | `f3061c81-6f35-479b-9da9-c5081b2d324d` | Ubisoft | store.ubi.com | `native_unverified` |
| Steep (Ubisoft) | `0d3fc644-86b5-498b-ab62-5aa1efac3fad` | Ubisoft | store.ubi.com | `native_unverified` |
| The Crew (Ubisoft) | `a4b574a0-b135-45a0-b830-e8d2e39701c1` | Ubisoft | store.ubi.com | `service_retired` |
| The Crew 2 (Ubisoft) | `139ab83a-b9c1-495d-aaa0-fd8183acaf69` | Ubisoft | store.ubi.com | `successor_native_unverified` |
| Tom Clancy's Rainbow Six: Siege (Ubisoft) | `05b75d94-3740-4be3-bed3-0e4560f29ae5` | Ubisoft | store.ubi.com | `native_unverified` |
| Tom Clancy's The Division (Ubisoft) | `6683b5b3-dfc0-4a4b-8327-c2316b86c4a3` | Ubisoft | store.ubi.com | `native_unverified` |
| Tom Clancy’s Ghost Recon Breakpoint (Ubisoft) | `ce84d363-35ec-4510-8dbe-0dab8f56f134` | Ubisoft | www.ubisoft.com | `native_unverified` |
| Tom Clancy’s Ghost Recon Wildlands (Ubisoft) | `38795a4b-f29f-4939-927b-44c4946d7e94` | Ubisoft | store.ubi.com | `native_unverified` |
| Tom Clancy’s The Division 2 (Ubisoft) | `af0cccd0-2106-4042-9e30-d2353e77801b` | Ubisoft | store.ubi.com | `native_unverified` |
| Trials Rising (Ubisoft) | `740aa720-74db-4185-9040-a12be46d54a8` | Ubisoft | store.ubi.com | `native_unverified` |
| Watch Dogs (Ubisoft) | `bc7f83d5-0cdd-4af9-b248-b48dc37e1eb4` | Ubisoft | store.ubi.com | `native_unverified` |
| Watch Dogs 2 (Ubisoft) | `9eb7a06b-78d5-4bf3-9bd6-f9aaa03aa854` | Ubisoft | store.ubi.com | `native_unverified` |
| Watch Dogs: Legion (Ubisoft) | `36ee174c-9859-4d05-880a-b39b1c6cd0ca` | Ubisoft | store.ubi.com | `native_unverified` |
| Watch Dogs: Legion of the Dead (Ubisoft) | `3f69bc3a-1495-4932-a412-8886ae359fad` | Ubisoft | store.ubi.com | `launch_mode_unbound` |
| World Of Sea Battle | `c31acae5-23ee-4377-ba70-b64c0cae5c5c` | Wosb Launcher | www.worldofseabattle.com | `native_unverified` |

## Ubisoft Connect (26)

* [Издатель](https://www.ubisoft.com/en-gb/game/the-crew/the-crew-2/news-updates/3u0la29yUBGBzYlwKp5QMZ): The Crew снята с продажи 14.12.2023, сервис завершён 31.03.2024, игра недоступна на всех платформах. [The Crew 2](https://www.ubisoft.com/en-us/game/the-crew/the-crew-2/news-updates/zs6ZFyLEQvKbFskEJZolR) получила Hybrid Mode 16.10.2025; это другой UUID. [Far Cry 3](https://www.ubisoft.com/en-us/games/far-cry-3) больше не поддерживает многопользовательский режим; [издатель](https://news.ubisoft.com/en-au/article/hSeUzlOfqN8ZLYSIw6u34/decommissioning-some-online-services-an-update) описывает отдельный срок прекращения онлайн-функций 01.10.2022 и условия сохранения загруженного DLC. Не считать прекращение онлайн-функций снятием всей игры.
* Конкретный отрицательный контроль: Steam [depot 1716751](https://steamdb.info/depot/1716751/manifests/) (config app 1716750, build 27254843) содержит только UbisoftConnectInstaller.exe. Манифест 2472729118411997173 (18.11 12:21:04 UTC) → 736551797744489506 (09.12 09:24:10 UTC). Его используют 107 приложений, включая снятую The Crew. [Steam-запись The Crew](https://steamdb.info/app/241560/depots/) изменилась 09.12 09:24:09, тогда как публичная игровая сборка 11261736 опубликована 18.05.2023 15:00:41 UTC. Движение общей зависимости/записи не является обновлением игры, её возрождением или доказательством самостоятельного обновления нативного лаунчера.
* [Valhalla 1.8.0](https://www.ubisoft.com/en-gb/game/assassins-creed/news/74wt4upd0nKmJsZDHo933S), 05.11.2026 14:00 UTC: загрузка Connect 12.27 GB, Steam 7.8 GB. Раздельная доставка, не доказательство различия установленных файлов. [Steam build 26142239](https://steamdb.info/app/2208920/depots/) от 13:57:12 UTC не является нативным маркером Connect.
* Watch Dogs: Legion и Legion of the Dead имеют одну ссылку магазина, разные UUID. [Июнь 2021](https://news.ubisoft.com/en-gb/article/1Z06YcAERnjxzQDtO4f7fD/welcome-to-watch-dogs-legion-of-the-dead) — отдельная PC alpha на Connect, [август 2021](https://news.ubisoft.com/en-us/article/6OwfxETzbL8ITXYUBcAx8M/watch-dogs-legion-assassins-creed-crossover-available-now) — выход режима в рамках TU5.5. Текущий режим запуска конкретной строки Drova не установлен.
* Поиск публичного точного API нашёл упоминания локальной библиотечной информации после запуска Connect, версии установщика и [исторический разбор](https://github.com/YoobieRE/uplay-install-reverse) локальных манифестов. Ни один не доказывает современный анонимный стабильный интерфейс метаданных нужного Windows-клиента. 19 хостов store.ubi.com, 6 www.ubisoft.com, 1 farcry.com; суффикс предложения магазина не приравнивать к ID установки. Не исследовались память, приватные сессии, установщики и запросы загрузки контента.

## Rockstar (3)

Раздельные Enhanced, Legacy и RDR2. Их Epic-строки имеют другие UUID (ce62e253-392a-484e-bdb1-536f1475233c, c857c1c2-84ea-416c-8640-ab7712f19b59, c8be4487-8ac1-453b-a160-3e290de5d173). [Официальная справка](https://support.rockstargames.com/articles/3Q7s5Wsyo4ZAkzv7z5p9s9/adding-steam-and-non-steam-installations-to-the-rockstar-games-launcher) прямо разделяет обнаружение установленной через Steam игры и управление её обновлениями. [RGL 1.0.111.3202](https://support.rockstargames.com/articles/3zpvDeoQQ5z6QIWBTN04pd/rockstar-games-launcher-update-1-0-111-3202-notes) от 10.12.2026 исправляет ярлыки; [1.0.111.3191](https://support.rockstargames.com/articles/71jDtUwkwkNeNyoAJC00ft/rockstar-games-launcher-update-1-0-111-3191-notes) от 08.12 затрагивает оверлей. Обе — версии лаунчера, не игровые сборки.

Steam [depot 1899671](https://steamdb.info/depot/1899671/manifests/) (RGL/SC config app 1899670, build 27241255) содержит два установщика и installscript_sdk.vdf. Общий манифест 2664286918078880347 (08.12 10:06:29 UTC) → 1485889209049850950 (10.12 10:00:45 UTC), входит в 13 приложений. [Enhanced](https://steamdb.info/app/3240220/depots/) public build 25971420 (27.10 10:00:40 UTC), [Legacy](https://steamdb.info/app/271590/depots/) 24129523 (14.07 09:01:57 UTC), [RDR2](https://steamdb.info/app/1174180/depots/) 13773296 (19.03.2024 10:12:09 UTC). Legacy/RDR2 имеют timestamp изменения записи 10.12 10:00:44 при старой игровой сборке. Steam и Epic маркеры не доказывают нативную доставку Rockstar. Установщики не загружались, подтверждённого публичного точного источника Rockstar нет.

## Другие площадки

### Gaijin — Active Matter

Не Enlisted. [Релиз 15.09.2026](https://activematter.game/en/news/318) разделяет Gaijin Store PC и Steam, [перенос аккаунта](https://activematter.game/en/news/288) не объединяет пакеты. [Справка](https://support.gaijin.net/hc/en-us/articles/29345657080210-How-to-Download-the-Game-Client) описывает доступ к загрузке после покупки и входа; не доказывает, что все метаданные закрыты. [Издатель](https://activematter.game/en/news/425) опубликовал 0.5.1.33 23.12. Steam app 2887580, [public build](https://steamdb.info/app/2887580/depots/) 27567248 → 27623237 в 11:20:42 UTC; [индекс истории](https://steampeaks.com/app/2887580/active-matter/update-history) связывает новость 11:25:42 с предыдущей сборкой. Отдельная доставка, связь новости с отпечатком ненадёжна. Не найден анонимный стабильный Windows-маркер Gaijin для Active Matter.

### LI Pass — Arena Breakout: Infinite

[Издатель](https://press.levelinfinite.com/en-US/Arena-Breakout-Infinite-Season-8-Launches-January-5-Dev-Talk-Reveals-N) анонсировал Season 8 на 05.01.2027, [settlement notice](https://www.arenabreakoutinfinite.com/en/news.html?content_id=9f13bcbfa07e9a4905aabdba2ed4b71ecf76) на 04.01. Точное время публикации неизвестно. [Steam](https://store.steampowered.com/app/2073620/Arena_Breakout_Infinite/) публикует отдельные beta/test-server события, [FAQ](https://store.steampowered.com/news/posts/?enddate=1756822234&feed=steam_community_announcements) разделяет Steam и официальный клиент при общем аккаунте. [Steam 2073620](https://steamdb.info/app/2073620/depots/) build 27228145 от 10.12 03:02:38 UTC, [launch config](https://steamdb.info/app/2073620/config/) имеет Steam-specific argument. Не установлен публичный нативный маркер LI Pass. В существующем аудите до 04–05.01 искать документированный источник; только после точной привязки — два чтения до и два после подтверждённой публикации. Не засчитывать beta, preload, Steam или установщик.

### Elementa — Silver Palace

Отдельный UUID от Epic (de2c8c1d-e792-4a61-9e40-9e2c281d6e2b). [Издатель](https://www.elementagames.com/en-us/newsDetail/?id=15) и [анонс](https://silverpalace.elementagames.com/zh-cn/newsDetail?id=242) — запуск Windows/EGS 14.12 в 03:00 UTC. [FAQ](https://silverpalace.elementagames.com/ko-kr/newsDetail?id=244) отделяет preload и retail, оба прежних тестовых клиента требуют новой установки. [Письмо](https://silverpalace.elementagames.com/en-us/newsDetail?id=376) от 19.12 сообщает начало работ 25.01.2027 05:59 UTC+8 (24.01 21:59 UTC) для Of Bygone Dreams and First Snow; время завершения не установлено. Общий аккаунт/ссылка Epic не доказательство пакета Elementa. Версия лаунчера отдельно от игры; точная публичная нативная метка не найдена. При появлении источника в ежедневном аудите до 24.01 проверить точную стабильную Windows-ветку до/после фактической доступности, исключив тесты, preload, Epic, мобильные и launcher-only события.

### Royal Quest

[Миграция 2024](https://royalquest.net/index.php?topic=358.0), [BASE support](https://baseplatform.online/support/ru/bs/rq/article/263/) и [Steam EULA](https://store.steampowered.com/eula/2962300_eula_1) демонстрируют переход старого лаунчера и связку аккаунтов, не тождество сборок. Сайт Royal Quest предлагает Steam, а BASE landing вернул требование cookies; точная связь UUID с BASE не доказана. Старый Steam app 295550 и текущий 2962300 — не нативный BASE ID. [Новости 16.12](https://steamcommunity.com/app/2962300/allnews/): перезапуск серверов 09:30–11:30 UTC без обновления, затем отдельное клиентское обновление. [Steam build 27441343](https://steamdb.info/patchnotes/27441343/) и [depot 2962301](https://steamdb.info/depot/2962301/manifests/) manifest 1059518396142559171 в 12:28:38 UTC отражают Steam, не BASE. Серверный reboot, OBT и Steam не должны влиять на native-only маркер. Публичный точный BASE feed не найден.

### World of Sea Battle

[Издатель](https://www.worldofseabattle.com/news/2d81d48a-1b71-4fa8-a4fc-477674f36a77) разделяет клиент Steam и standalone при общем сервере/аккаунте. [B22](https://store.steampowered.com/news/app/2948190/view/711169304784011492) добавил macOS/Linux варианты; [новости](https://www.worldofseabattle.com/steam-news) — B22 Patch #1 23.12, а также hotfix без номера. [Steam app 2948190](https://steamdb.info/app/2948190/depots/) build 27608095 опубликован 23.12 08:00:47 UTC, depots Windows 2948191, Mac 2948192, Linux 2948193. Отдельная доставка и номер патча не доказательство standalone. Исторические упоминания Xsolla не устанавливают текущий проект/ID. [Документация Xsolla](https://developers.xsolla.com/dev-resources/faq/launcher/?audience=pa_legacy) допускает отличие standalone/Steam при одинаковой сборке; [game settings](https://developers.xsolla.com/distribute-game/launcher/integration-guide-new/configure-game-settings/) разделяют выбранную сборку игры и версию лаунчера. Нет документированного точного анонимного нативного маркера Wosb. Не угадывать project ID, не загружать установщик.

## Строки без requiredAccount

### Star Citizen

[Официальный devtracker](https://robertsspaceindustries.com/en/community/devtracker/) подтверждает публикацию LIVE 5.0 и отдельный Hotfix Central 23.12. [Зеркало](https://scuplift.com/en/uplink/p/27) обновило текст: LIVE client 13468618 → 13486822, optional HOTFIX закрыт, DGS 13468618, новая DGS-сборка только на отдельных shards; раньше 13478997 был отдельным DGS canary. Заголовок набора данных отстаёт (13468618). Это наблюдение вторичного издания, не два прямых чтения. [RSI](https://support.robertsspaceindustries.com/hc/en-us/articles/115013373508-Install-the-RSI-Star-Citizen-Launcher) различает доступные аккаунту каналы и версию лаунчера; [исторический анализ](https://blog.midi12.re/game-launcher-analysis/) описывает авторизованную библиотеку/claim, но не устанавливает актуальность всех эндпоинтов. Не запрашивались токены, подписанные URL, приватные каналы или пакеты. Строго разделить LIVE клиент, PTU, HOTFIX и DGS; доказанный LIVE CL может измениться при том же отображаемом 5.0.

### Minecraft

Точный edition отсутствует. [Официальный PC store](https://www.minecraft.net/en-us/store/minecraft-java-bedrock-edition-pc) объединяет Java и Bedrock. Поиск UUID/названия по основной ветке не вернул совпадений; это не полный поиск по истории. [Java 26.4.1](https://www.minecraft.net/en-us/article/minecraft-java-edition-26-4-1) от 17.12 и [Bedrock 26.71](https://feedback.minecraft.net/hc/en-us/articles/51139845580557-Minecraft-Bedrock-Edition-26-71-Hotfix-Changelog) от 15.12 — разные каналы, у Bedrock отдельные платформенные сроки.

Для Java есть перспективный публичный [index](https://piston-meta.mojang.com/mc/game/version_manifest_v2.json) и version JSON с отдельным downloads.client. [Prism](https://github.com/PrismLauncher/meta-upstream/blob/master/mojang/version_manifest_v2.json) и [PolyMC](https://github.com/PolyMC/meta-upstream/blob/master/mojang/version_manifest_v2.json) отразили stable 26.4.1, releaseTime 17.12 14:36:40 UTC, version JSON digest 2e78ccd27d8b41f8450ba452a9d47689ee544578. Это зеркала одного upstream, не два прямых чтения. Старое зеркало отстаёт на 26.4. [Известный случай 26.3](https://github.com/horizon-rust/horizon/issues/18223) — republication 18.11 изменил version JSON digest на ead839cbccf0ddf013c3f935f2840080b5cb0d26 при прежних reported client/server JAR digests; библиотеки отдельно не подтверждены. Java client-binary alert должен сравнивать именно проверенный client digest, не метаданные, snapshot, assets/server или Bedrock. Контент требует отдельно определённого маркера. До подтверждения edition по точному UUID не обращаться за пакетами и не регистрировать; затем два независимых bounded чтения index и точно связанного version JSON, без загрузки JAR.

### GTA5RP

[Главная](https://gta5rp.com/) и [установка](https://wiki.gta5rp.com/docs/start/install) разделяют GTA V Legacy, проектный лаунчер и контент. [Руководство](https://wiki.gta5rp.com/docs/start/first-entry) обновлено 23.12.2026, различает загрузку файлов через GTA5RP launcher и прямой RAGE:MP login. Оно подтверждает опубликованные инструкции, не состояние сервера или runtime. [Анонс RAGE:MP](https://rage.mp/forums/topic/26561-long-term-eco-system-integration-pt-ii-final-outreach-cd/) называл 31.08.2026 срок прекращения поддержки, но [проект публиковал обновление 22.12](https://gta5rp.com/news/update_22_12_26) (повторное открытие источника недоступно; актуальность инструкций отдельно подтверждена). Нельзя признать весь проект закрытым или перейти на FiveM только по статусу RAGE. В сохранённых fixtures есть точное название, UUID, useDefaultDesktop, но нет привязки пакета. Игра, платформа, проектный лаунчер и контент — четыре разные сущности. Публичный точный метаисточник GTA5RP не установлен.

### Metacity и Desktop

Metacity: нет ни ссылки, ни account, ни внешнего кода. По названию находятся разные продукты, например [Metacity Patrol](https://www.altlabvr.com/metacity-patrol) для Meta Quest; совпадение названий не доказывает identity. Индексированный поиск UUID/названия в репозитории совпадений не дал. Строка остаётся неопознанной.

Desktop: точный UUID и название известны в сохранённых fixture; ссылка на общий корень Steam Store не указывает приложение. Это услуга доступа к рабочему столу, не самостоятельная игра. Не добавлять watcher-объект по такому URL, не менять UI или настройки пользователя.

## Матрица будущих проверок

Отрицательные сценарии для следующих адаптеров (предлагаемые, не заявка на уже выполненные тесты):

| Сценарий | Ожидание |
| --- | --- |
| Общий updater/installer dependency либо дата записи изменились, проверенные нативные маркеры неизменны | 0 событий игр; не более одного события отдельно допущенного лаунчера |
| Native Enhanced изменился, Legacy/RDR2 неизменны | 1 событие Enhanced, без fan-out |
| Разные Steam/EGS/standalone или платформы | Нет нативных событий по маркеру чужой доставки |
| Снята с продажи / остановлены онлайн-функции | Отдельная lifecycle классификация, не новое обновление игры |
| Server reboot, optional hotfix, DGS, OBT, preload, draft, snapshot | Не подменяют retail client |
| Изменился подтверждённый стабильный клиент при прежнем version label | 1 событие нужного объекта |
| Внешний JSON, server/asset digest изменился при прежнем Java client digest | 0 событий Java client-binary |
| Неоднозначный edition, неизвестный UUID, общий store URL | Нет регистрации или событий |
| Временно недоступный либо расходящийся источник | Сохранить последнее корректное наблюдение, не выдавать изменение или откат |

Повторять только при новом доказательстве, в пределах [условий допуска](../../specs/v2/update-source-admission.md) и [регистрации](registration.md). Сначала точный product/account/channel/component и две независимые согласованные bounded публичные метаданные, затем отдельный пробник/fixtures и отключённая регистрация; не заменять эти требования публикацией, Steam-записью, версиями установщика, общим аккаунтом или путём магазина. На этом этапе никаких изменений runtime, реестра или покрытия; общая задача #25 остаётся открытой.

## Уточнение идентичностей · 2026-12-27 UTC

Два совпадающих публичных среза (03:49:50–55, 03:49:55–56 UTC)
дополнительно исследовали доступные `title`, `displayName`, `aliases`,
`descriptionEn`, `descriptionRu`, `publisher`, `developer` только
по заранее заданным словам, без сохранения описаний. Для Minecraft
`a1489bb9-f20c-4076-929c-c725cf21e022` не найдено точного признака
Java Edition, Bedrock, Windows 10/11, Pocket Edition либо Microsoft Store;
`useDefaultDesktop=true` не определяет издание. Для Metacity
`ed156ce7-b1c4-4817-998c-7c21039a0988` нет точного совпадения с
рассмотренными именами/платформами, для Arena Breakout: Infinite
`39e835b0-44a1-4bc9-9fb5-98bad5fdc959` нет признака native-кода
или конкретной версии в проверенных полях; `useDefaultDesktop=true`
не идентифицирует доставку. Это ограниченный текстовый контроль,
не доказательство отсутствия всех возможных идентификаторов. Не
подставлять Java manifest, Steam-сборку или предполагаемый лаунчер.
Никаких запросов к игровым серверам, авторизации или скачивания.

## Сверка Ubisoft 2026-12-28

Две целевые проекции 03:49:27–30 и 03:49:30–31 UTC, HTTP 200 обе,
подтвердили 25 из прежних 26 UUID Ubisoft. Starlink: Battle for Atlas
(`f3061c81-6f35-479b-9da9-c5081b2d324d`) отсутствует в полном
каталоге, не изменён на другой аккаунт. Историческая строка
сохраняется в таблице; это не подтверждает прекращение продажи,
доставки Windows-клиента или лицензии. Покрытие не изменилось.
