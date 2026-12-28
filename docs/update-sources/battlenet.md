# Battle.net: европейские метаданные Windows

Refs #25. Существующий публичный источник: `http://us.patch.battle.net:1119/<код>/versions`.
Регион задаёт строка `eu`, а не имя узла. Используются только разрешённые
коды основного канала. Отпечаток — прежний `BuildId:BuildConfig`.
`bna` — лаунчер, не версия игры. Транспорт HTTP не подтверждает
подлинность ответа криптографически; транспорт watcher не менялся.

## Два чтения 2026-12-22 (UTC)

Анонимный внешний Python-замер: отдельные запросы без локального кеша,
без редиректов и загрузки патчей, лимит 2 МиБ, до четырёх одновременных
запросов. Все 16 чтений вернули совпадающие пары EU-метаданных.

| Код | Время отправки UTC | VersionsName | Отпечаток |
| --- | --- | --- | --- |
| wow | 06:00:13, 06:00:18 | 12.1.7.71586 | `71586:33705b012b953d21be161436f5bdec70` |
| d3 | 06:00:13, 06:00:18 | 2.8.0.99920 | `99920:e34fc3fb7831a77e0ad7def0bb399ac7` |
| osi | 06:00:13, 06:00:18 | 3.4.95032 | `95032:c8f3ac29c1df18abe4af832b77c8d3c1` |
| fenris | 06:00:13, 06:00:21 | 3.3.1.74542 | `74542:138f893edd7ec85c3164f0a714f3b21c` |
| s2 | 06:00:17, 06:00:21 | 5.0.17.98745 | `98745:7a5f5cc89bdea88ce578d43e6834dd26` |
| pro | 06:00:17, 06:00:21 | 2.26.0.1.156318 | `156318:5617b04ce78ffaadd1cc790d66c8ab0f` |
| hsb | 06:00:17, 06:00:21 | 37.2.2.260747.258741 | `260747:637b5302424e186d75e446d89f36071e` |
| bna | 06:00:17, 06:00:24 | 2.54.2.18141 | `18141:edd87b8ec3b23319c3ad4c399e80c8a4` |

Повторить общим Rust-декодером:
`cargo run --locked --manifest-path rust-watcher/Cargo.toml --example probe_battlenet -- --live wow`
(для лаунчера — `bna`). Без флага сеть не открывается.
Пара чтений подтверждает воспроизводимость, но не смену Windows-сборки.
Публичное объявление выпуска и совпадение с установленным клиентом остаются
отдельными проверками. PTR и beta не подставляются вместо основной ветки.

## Пробелы

Две сверки каталога в 06:00:18 и 06:00:24 UTC: всего 1000 строк, 13 с
точным аккаунтом `Battle.net`, из них семь уже в реестре. Шесть остальных:

- Call of Duty: Modern Warfare 2. Campaign Remastered: `1489cc1f-ddfa-4b1d-8f83-237e154ce01f`.
- World of Warcraft: The Burning Crusade: `74ec5170-eeb4-4f8b-8504-3101615a769d`.
- Call of Duty: Vanguard: `9b1540c7-a36b-4342-89a5-31573ba4e8fc`.
- Call of Duty: Warzone: `a2071e93-94a1-4eb3-9f94-f8bf9e588d48`.
- Call of Duty: Modern Warfare II | Warzone 2.0 (Battle.net): `c273bdb8-f76c-4711-a546-c6fce314968f`.
- Call of Duty: Black Ops 4: `dbdaafb6-be83-46f0-b67a-444aee60cfd2`.

Название не подтверждает код клиента; розничный WoW не доказывает версию
The Burning Crusade. Два ярлыка Warzone не доказывают общий или раздельный
Windows-клиент. Для этих ID не установлены независимые точные связи кода,
региона и канала. Регистрация, отпечатки и покрытие не менялись.

## Повторная сверка шести строк · 2026-12-23–24 UTC

В трёх парах анонимных чтений каталога (23 декабря 14:53:43–48 и
17:56:40–49, 24 декабря 03:00:52–03:01:02 UTC) каждый раз получен HTTP 200.
Для каждого UUID была одна строка с ожидаемым названием и аккаунтом
`Battle.net`. Пара чтений для каждой группы дала одинаковые ссылки без
параметров и не обнаружила явных полей идентификатора клиента
(`externalId`, `platformId`, `appId`, `productCode`, `launcherProductId`,
`battleNetProductId`, `battleNetProductCode`, `gameCode`, `launcherId`).
Хост ссылок — `shop.battle.net`.

| UUID | Путь магазина | Кандидат, не регистрация |
| --- | --- | --- |
| `74ec5170-eeb4-4f8b-8504-3101615a769d` | `/family/world-of-warcraft-classic` | [wow_anniversary](https://blizztrack.com/view/wow_anniversary) |
| `a2071e93-94a1-4eb3-9f94-f8bf9e588d48` | `/family/call-of-duty-warzone` | [auks](https://blizztrack.com/view/auks), общий клиент |
| `c273bdb8-f76c-4711-a546-c6fce314968f` | `/product/call-of-duty-warzone-2` | Неоднозначно: [nina](https://blizztrack.com/view/nina) или общий auks |
| `1489cc1f-ddfa-4b1d-8f83-237e154ce01f` | `/family/call-of-duty-mw2cr` | [lazr](https://blizztrack.com/view/lazr) |
| `9b1540c7-a36b-4342-89a5-31573ba4e8fc` | `/product/call-of-duty-vanguard` | [fore](https://blizztrack.com/view/fore) |
| `dbdaafb6-be83-46f0-b67a-444aee60cfd2` | `/family/call-of-duty` | [viper](https://www.blizztrack.com/view/viper) |

### Исторические EU-записи индексатора

Это наблюдения одного стороннего индексатора, не свежие чтения
`us.patch.battle.net` и не версия клиента на станции. Даты ниже — время
индексации. Для Remastered год в записи не показан.

| Кандидат | Дата/время UTC | VersionsName | BuildId:BuildConfig |
| --- | --- | --- | --- |
| wow_anniversary | 18.12 22:52, 22.12 20:15 | 2.5.6.71321 | `71321:0c070d56affcc6badec52bba22f56de3` |
| auks | 18.12 18:01, 21.12 18:02 | 4.3.0.30137993 | `30137993:fbbbf75611d5e36f0207e6fb4121f542` |
| nina | 01.07 16:03 | 2.2.0.27582470 | `27582470:2129d73b1f2cdd7c2bcd569455a739fa` |
| lazr | 10.06 22:11, seqn 457026 | 1.1.3.1279292 | `1279293:dd76e66e5bd5c0c17eb078c2841cde00` |
| fore | 24.09 17:11 | 1.27.0.26122688 | `26122688:f14d8772c83fc629b210b24bcc06c8f5` |
| fore | 24.09 18:39 | 1.28.1.28520525 | `28520525:b669b4991e594491781a7bfacffc6608` |
| viper | 28.07 16:01 | 1.23.5.27458377 | `27458377:f9c7102b3ee2950a6e98a338fdcc9d91` |

- [Blizzard о PTR 2.5.6](https://us.forums.blizzard.com/en/wow/t/the-burning-crusade-classic-anniversary-fury-of-the-sunwell-ptr/2450833):
  отдельный канал; ссылка на семейство Classic не выбирает его или Anniversary.
- [Activision, 29 июля 2025](https://www.callofduty.com/blog/2025/07/call-of-duty-black-ops-6-warzone-zombies-season-5-announcement.html):
  MWII и MWIII вынесены в отдельные установочные пакеты; в основном
  клиенте остался Warzone. Это подтверждается раздельными инструкциями
  [MWII](https://support.activision.com/uk/en/modern-warfare-ii/articles/modern-warfare-ii-installation-and-setup)
  и [Warzone](https://support.activision.com/warzone-2/articles/warzone-2-installation-and-setup).
  Исторический идентификатор компонента Warzone в
  [зеркале конфигурации auks](https://blizztrack.com/config/auks/pc/2cf0227fcbf6b68245245940934a2b3e)
  — `auks-mwiii-warzone`. Это не доказательство отдельной сборки MWIII
  или Warzone и не конфигурация точного декабрьского снимка. Изменение общего
  клиента само по себе не доказывает обновление отдельно Warzone.
- [FAQ Remastered](https://support.activision.com/content/atvi/support/web/en/modern-warfare-2-remastered/articles/call-of-duty-modern-warfare-2-faq.html)
  и [установка Vanguard](https://support.activision.com/content/atvi/support/web/en/vanguard/articles/vanguard-installation-and-setup.html)
  подтверждают канал Battle.net, но не соответствие UUID кодам.
  В зеркалах конфигураций [lazr](https://www.blizztrack.com/config/lazr/pc/ccd6442568d0947402f75ab067051d07),
  [fore](https://www.blizztrack.com/config/fore/pc/8ebb9a61cdfd6673b73507851cecaa17)
  и [viper](https://www.blizztrack.com/config/viper/pc/167aacdff21c1c9aa79576ce3e4b85df)
  указаны соответствующие Windows-продукты и идентификаторы. Remastered —
  не MWII 2022; для Vanguard `forec` / `forev1` — не основной канал.
  [zeus](https://blizztrack.com/view/zeus) — Black Ops Cold War, не BO4.

### Проверки без изменения охвата

У `wow_anniversary` между двумя декабрьскими снимками изменился только
CDN Config; у `auks` — только Product Config. У `fore` изменились
BuildId и BuildConfig при неизменном Product Config; у `lazr` отображаемая
версия заканчивается на 1279292, а BuildId равен 1279293.
Синтетические тесты декодера закрепляют эти различия: CDN/Product Config
не влияют на отпечаток, изменение сборки влияет, VersionsName читается
отдельно от BuildId. Для старого снимка viper не следует выводить откат
из различий кешированных страниц. Ни одна из шести строк не привязана
к точному Windows-продукту/компоненту. Нет новых разрешённых кодов,
изменения покрытия или новых запросов к исходному серверу Blizzard. Перед
регистрацией необходимы точная привязка и два независимых чтения исходного
публичного источника, а не только совпадение названия или магазина.

## Новая строка World of Warcraft: Forever · 2026-12-26 UTC

Два полных чтения каталога (03:49:00–04 и 03:49:04–07 UTC)
совпали: 1000 строк, 786 Steam, 214 вне Steam, 18 совпадений
с действующим реестром, 196 без допуска. Новая строка в очереди
Battle.net (теперь семь непокрытых). Два дополнительных точечных
среза (03:49:53–55, 03:49:55–57) подтвердили уникальный UUID
`b64125c3-5ed8-47dd-ade5-7a3d48d7a415`, аккаунт `Battle.net`,
название World of Warcraft: Forever, точную страницу издателя
`worldofwarcraft.blizzard.com/ru-ru/forever` без query, явного
внешнего ID в проверенных полях нет.

- [Издатель](https://worldofwarcraft.blizzard.com/en-us/news/24302093/carve-a-new-path-with-world-of-warcraft-forever)
  описывает отдельную постоянную версию WoW, запуск 4 ноября.
  [PTR 1.60.2](https://us.forums.blizzard.com/en/wow/t/the-wow-forever-patch-1602-public-test-realm/2452142)
  (16 декабря) требует отдельного клиента, выбираемого в Battle.net.
  Не подставлять PTR, beta, WoW Retail или Classic.
- [Текущая конфигурация продукта в зеркале](https://blizztrack.com/config/wowf/pc/0d21f2f209a32c57f8c9b838cb35fd0a):
  `product=wowf`, отдельная подпапка `_forever_`, Windows `Wow.exe`,
  NGDP; общий тег `wow` не является кодом игры. Данные также
  отличают Windows от macOS и общий компонент от кода продукта.
  [Индексатор PTR](https://blizztrack.com/view/wow_classic_beta) указывает
  отдельный код. Это идентификация продукта, не чтение артефакта или
  доказательство установленной версии.
- [Индексатор wowf](https://blizztrack.com/view/wowf?type=versions)
  EU 22 декабря 20:15 → 22:02 UTC: `1.60.1.71542` /
  `71542:8974db196b2e67b4609f41ce1a88f552` →
  `1.60.1.71619` / `71619:2544a6cbf19971cf97258bcc87b3285c`.
  Это исторические записи одного индексатора, не самостоятельно
  наблюдавшийся переход или подтверждение публикации конкретного патча.

Два независимых анонимных чтения существующего фиксированного формата
`http://us.patch.battle.net:1119/wowf/versions` через Python:
03:49:27–30 и 03:49:30–33 UTC, HTTP 200, без редиректов,
20 с/2 МиБ, одна строка EU, одинаковые
`1.60.1.71619` / `71619:2544a6cbf19971cf97258bcc87b3285c`.
HTTP не обеспечивает криптографическое подтверждение источника.
Не запрашивались конфигурации, манифесты, патчи или учетные данные.
Сопоставление уникальной ссылки издателя и отдельного продукта Windows,
не общее название Warcraft, позволяет подготовить отдельный точный адаптер.

Первый этап: регистрируем только `public:battlenet-wow-forever`
Windows/EU, выключенным, с существующим общим лаунчером
`battlenet:launcher-eu`. Общий BuildId:BuildConfig-декодер без изменений
для прежних объектов; новый фиксированный код отдельно проверяет
числовую метку версии и 32 hex-символа BuildConfig. Два успешных чтения именно Rust-пробником приведены ниже; проверка
установленного клиента и независимое подтверждение нового релиза
остаются отдельными.
Покрытие на этапе регистрации остаётся 18/214.

**Rust 26.12 03:51:59 UTC**: два независимых экземпляра Metadata и
HTTP-клиента, `probe_battlenet -- --live wowf`, совпали с парой Python:
`1.60.1.71619` / `71619:2544a6cbf19971cf97258bcc87b3285c`,
`status=match`. Обычное изолированное анонимное подключение (без
учётных данных), прежний HTTP-транспорт. Без флага пробник завершился
кодом 2 без запроса. Для воспроизведения:

```sh
cargo run --locked --manifest-path rust-watcher/Cargo.toml --example probe_battlenet -- --live wowf
cargo test --locked --manifest-path rust-watcher/Cargo.toml public_source_tests
```

Синтетические проверки: точный фиксированный запрос без авторизации,
чужой ID/код/PTR/регион/тип/OS без запроса, нет EU, несколько EU,
нечисловая версия и короткий BuildConfig отклоняются; тихая
инициализация, повтор, обновление, откат, повреждённый ответ и
перезапуск через общий тест публичной регистрации. Первый этап не
включает опрос. Следующий PR после подтверждённой выкладки меняет
только `enabled`; новый действительный переход ещё не наблюдался.

## История переходов и региональный контроль · 2026-12-27 UTC

PR №58 установил выключенную регистрацию (Deployment healthy
26.12 04:08:23 UTC). PR №59 включил только запись
`public:battlenet-wow-forever` (Deployment healthy
26.12 04:25:53 UTC); две пары замеров выше остаются исходным наблюдением
этого источника, не самостоятельно наблюдавшимся переходом.

Две публичные истории дополнительно подтверждают прошлый переход
`1.60.1.71542 → 1.60.1.71619` продукта `wowf`:

| Архив | Первое наблюдение старой сборки UTC | Первое наблюдение новой UTC |
| --- | --- | --- |
| [Grimlight, 71542](https://grimlightdepot.com/builds/1.60.1.71542/) / [71619](https://grimlightdepot.com/builds/1.60.1.71619/) | 18.12 00:57:50 | 22.12 22:00:52 |
| [Postgame](https://postgame.news/builds/blizzard/wowf) | 18.12 01:00 | 22.12 22:08 |

Оба архива используют данные Blizzard; это отдельные индексаторы,
не два новых чтения Rust, точное время публикации издателем или
проверка доставки уведомления. [Объявление Blizzard о настройке
классов](https://eu.forums.blizzard.com/en/wow/t/mage-tuning-incoming-23-december/653109/1)
привязывает изменения к обслуживанию в каждом регионе 23 декабря,
но не к конкретному BuildId — EU-сборку наблюдали накануне.

Контрпример к синхронному обновлению регионов:
[71091](https://grimlightdepot.com/builds/1.60.1.71091/) после 71037:
US 24.11 15:19:50, EU 25.11 02:17:54 UTC. Следующий
[71139](https://grimlightdepot.com/builds/1.60.1.71139/)
25.11: EU/US 19:13:31, KR/TW 20:47:32, CN 21:33:02.
Синтетический тест `wow_forever_staggered_region_rollout_emits_only_eu_transition`
использует вымышленные BuildId/BuildConfig, настоящий HTTP-диспетчер
и SQLite-журнал: исходное EU-наблюдение тихое; US-first и повтор не
создают событие; переход EU создаёт одно; после перезапуска, повтора
и смены остальных регионов новых событий нет.

Для оставшихся шести недопущенных Battle.net UUID дополнительная
сверка полей каталога 27.12 03:49:50–56 UTC не нашла явного кода
у TBC, Remastered, Vanguard, BO4. Текстовые совпадения имени не
являются идентификатором установленного клиента. Публичные таблицы
сторонних средств могут противоречить друг другу: [сканер
NonSteamLaunchers](https://github.com/moraroy/NonSteamLaunchers-On-Steam-Deck/blob/main/NSLGameScanner.py)
указывает FORE как Vanguard, LAZR как Campaign Remastered, AUKS как
Call of Duty, но [другая таблица](https://git.romarr.app/romarr/romarr/src/commit/3be1f08e54d40238aee411658604c8f7d23bcb8a/romarr/launchers.py)
подставляет для FORE Modern Warfare III и LAZR Modern Warfare II.
Это пример риска сопоставления по названиям; не использовать ни одну
таблицу как достаточное доказательство Drova UUID → native code.
Реестр и отпечатки не изменены; новых прямых чтений Blizzard не было.

## Свежесть ответа и откат (2026-12-27)

[История WoW Forever](https://blizztrack.com/view/wowf?type=versions)
указывает номер файла versions 4207043 для EU 71542 (22.12 20:15 UTC)
и 4207362 для EU 71619 (22:02 UTC), отдельно summary 4207363.
Это два исторических наблюдения одного индексатора, не доказательство
гарантированно монотонного порядка, области номера или поведения
при повторной публикации прежней сборки. В архиве отдельно фигурирует
старый summary 10000051, его область не установлена.
[Документация сторонней реализации Ribbit](https://cascette-rs.readthedocs.io/en/latest/protocols/ribbit.html)
описывает номер файла и сравнение для инвалидации кеша; спецификации
издателя с гарантиями свежести/сброса при откате не найдено.

В синтетической модели EU-выбора и журнала прежний ответ после нового
даёт тот же вход, что и реальный откат: A→B→A→B даёт три события.
Это не наблюдение сбоя у Blizzard и не запуск Rust-теста.
Имеющийся lifecycle-тест намеренно принимает настоящий откат.
Не подавлять меньшие BuildId или повторные отпечатки. До получения
доказательства семантики источника разделение остаётся открытым.
Будущий контроль должен различать устаревший A после B (без лишних
событий при восстановлении B) и вновь опубликованный A (одно событие),
а также пропуск/сброс номера, иной регион и CDN-only изменения.
