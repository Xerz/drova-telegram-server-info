# Origin / EA app Windows source audit · 2026-12-24 UTC

Refs #25. **Held: no confirmed anonymous native Windows build source for this
provider group.** No new registration, coverage, notification, entitlement
checks or native game/launcher downloads.

## Exact catalogue identity and migration

Retained two bounded anonymous Drova catalogue samples on 2026-12-24
03:54:08–10 and 03:54:11–15 UTC agree on 58 distinct rows with the exact
`requiredAccount=Origin`; 55 old Origin storefront URLs, one EA website
(Squadrons), one Steam shop host (Rivals), one missing URL (FIFA 22). None has
an explicit external offer or launcher code. These are catalogue identities,
not confirmed install channels. No catalogue read was repeated just to obtain
the same list.

The [2022 EA app announcement](https://www.ea.com/news/ea-app) and
[EA support](https://help.ea.com/en/articles/platforms/troubleshoot-ea-app-error-codes/)
establish that EA app replaced the Windows Origin platform. The
[Origin Services entry](https://www.ea.com/legal/service-updates/i-q)
lists 2025-04-17. This is a platform-level retirement, not an instruction
to rename the exact Drova account or remap the 58 rows. The
[EA app FAQ](https://www.ea.com/ea-play/faq) and
[game download guide](https://help.ea.com/en/articles/platforms/download-and-play-ea-app-games/)
also distinguish EA app, Steam and Epic installs; needing an EA launcher
or linking an EA account does not bind a Steam/Epic package to a native EA build.

## Separate sale, subscription and online service evidence

Publisher references:

- [EA June 2022 third-party catalogue changes](https://www.ea.com/ea-pc-third-party-titles-2022)
  ([UK](https://www.ea.com/en-gb/ea-pc-third-party-titles-2022),
  [Canada](https://www.ea.com/en-ca/ea-pc-third-party-titles-2022)).
  Indexed publisher lists and localized results establish the affected titles.
  As of 2022-06-13, EA stopped new sales of listed third-party titles on
  Origin, while access to titles previously purchased was intended to continue.
  The list has 20 exact-name matches in the retained Drova group. That is a
  sale classification, not a check of today's license library or download
  availability. The currently inaccessible direct English article was not
  fabricated as a live metadata read.
- [EA Play removals](https://www.ea.com/ea-play/terms/service-games-updates).
  Membership removal affects subscription access but does not imply loss
  of separately acquired licenses. 15 exact affected rows on this PC list,
  plus Dungeons 3 EA Play Pro on 2026-12-10 (A-H service table); The Sims 4
  entitlement bundle replacement is a separate change, not loss of the base
  game. AO Tennis without the 2 suffix is **not** assigned to AO Tennis 2.
- [Online service updates A–H](https://www.ea.com/legal/service-updates/a-h),
  [I–Q](https://www.ea.com/legal/service-updates/i-q),
  [R–Z](https://www.ea.com/legal/service-updates/r-z). Affected platform and
  edition matter. 13 exact PC/EA rows have EA retirement notices, including
  Anthem; Batman: Arkham Origins adds a third-party notice from
  [WB Games](https://dcgamessupport.wbgames.com/hc/en-us/articles/1500001547082-Batman-Arkham-Origins-Online-Services),
  which explicitly preserves its offline campaign. No server was contacted.
  A retirement notice for online features is not proof the client cannot be
  installed or launched, nor a statement that its build is unchanged.
- [BioWare Anthem notice](https://www.ea.com/ru/news/anthem-game-update),
  2025-07-03, explicitly states online-only play ends 2026-01-12; the FAQ
  also mentions preparation for live server closure January 13. The service
  list independently gives January 12 for EA app. This is the one exact
  full-game shutdown in this audit, not a currently probed server status.
  The EA Play removal in August 2025 is distinct.
- For Rivals, the [EA 2013 release announcement](https://news.ea.com/press-releases/press-releases-details/2013/EA-Revs-Up-for-the-Next-Generation-of-Gaming-With-Need-for-Speed-Rivals--The-Only-Racing-Game-on-PlayStation-4/default.aspx)
  explicitly names Origin PC; the [published FAQ](https://forums.ea.com/discussions/need-for-speed-franchise-discussion-en/need-for-speed-rivals---faq/9351991)
  describes single-player play. This is historical evidence, not proof of
  present offline entitlement or installed version. Its current Drova Steam
  link does not override account Origin.
- Titanfall's [Respawn announcement](https://twitter.com/Respawn/status/1466097260836519938)
  is no longer directly retrievable in this reader; it is reproduced in
  [contemporaneous reporting](https://gameinformer.com/2021/12/01/titanfall-delisted-from-storefronts-but-its-still-playable-for-those-that-already-own-it).
  The developer discontinued sales December 1, 2021 and intended to leave
  servers available to existing owners. EA's own subscription table confirms
  March 1, 2022 removal. This is not a present server or install check, and
  cannot be assigned to Titanfall 2.

Edition controls: publisher's [2015 Battlefront](https://news.ea.com/press-releases/press-releases-details/2015/Lets-Play-Star-Wars-Star-Wars-Battlefront-Begins-Launching-across-the-Galaxy-Today/default.aspx)
and [2017 Battlefront II](https://news.ea.com/press-releases/press-releases-details/2017/Become-the-Hero-in-Star-Wars-Battlefront-II-Launching-Across-the-Galaxy-Today/default.aspx)
releases for Origin PC are distinct from the explicitly classic editions in
EA's 2022 sales list and 2014 service list. The generic old storefront names
do not establish an exact build ID. Likewise
[Burnout Paradise Remastered](https://www.ea.com/games/burnout/burnout-paradise-remastered)
is not the 2008 edition, and
[Need for Speed 2015](https://www.ea.com/games/need-for-speed/need-for-speed)
specifies a persistent network requirement; do not treat an online requirement
as evidence of retirement.

## Source candidates and exclusions

| Candidate | Verified evidence and why held |
| --- | --- |
| Legacy Origin offer metadata | [FriendsOfGalaxy source](https://github.com/FriendsOfGalaxy/galaxy-integration-origin/blob/master/src/backend.py) documents a historically public-named supercat route taking an exact offer ID via an injected HTTP client (also used for account entitlements). None of the 58 rows carries such an ID. The route's name and catalogue data do not establish an anonymous current Windows install fingerprint. [Playnite's maintainer](https://github.com/JosefNemec/PlayniteExtensions/issues/448) documented integration failures around Origin shutdown, not a supported current update API. No legacy endpoint call or guessed ID. |
| Current EA app integration | [Lutris EA app source](https://github.com/lutris/lutris/blob/master/lutris/services/ea_app.py) uses authenticated EA GraphQL/library calls. [Playnite EA library releases](https://github.com/Jeshibu/PlayniteExtensions/releases) likewise document ongoing authentication changes. These are owned library integration routes; they do not prove a public anonymous game-build feed. No auth, login, cookies, tokens, private files, client impersonation or alternate route attempted. |
| Offer vs installed content | The [Lutris integration issue](https://github.com/lutris/lutris/issues/4996) describes differences between launch content IDs in local installed-game manifests and store offer IDs. These are not verified Drova bindings; no installed files were accessed. |
| EA app installer | [WinGet's public package manifests](https://github.com/microsoft/winget-pkgs/tree/master/manifests/e/ElectronicArts/EADesktop) describe Windows installer package version and hash, not the current EA app native updater marker or individual game payload. [A historical hash mismatch](https://github.com/microsoft/winget-pkgs/issues/107100) demonstrates installer metadata can lag mutable download URLs. [EA app self-update instructions](https://help.ea.com/en/articles/platforms/ea-app-download-install-update/) describe startup/update behavior but expose no public stable updater marker. No installer URL followed or installer bytes read; package feed is not a replacement for game metadata. |
| The Sims 4 | Publisher release notes disclose explicit PC game version and separate Mac/console versions (details below), useful as a publication anchor. They are shared across PC distribution links and do not prove an EA app install artifact, exact offer ID, digest or complete release enumeration. |
| Apex Legends | [Official December 16 update](https://forums.ea.com/blog/apex-legends-game-info-hub-en/apex-legends-latest-update-12162026/13936854) distinguishes December's split change from midseason update planned for January 5, 2027, patch notes January 4. [EA PC anti-cheat transition notice](https://www.ea.com/games/apex-legends/apex-legends/news/javelin-anticheat-announcement) refers to a game update; not EA app self-update or a native Windows build marker. No EA-specific version/hash established, no publication hour inferred. |

### The Sims 4 — useful published version, no distribution proof

| Date | Explicit publisher PC version | Mac version | Source |
| --- | --- | --- | --- |
| 2026-12-01 | `1.130.60.1030` | `1.130.60.1230` | [Update](https://www.ea.com/games/the-sims/the-sims-4/news/update-12-1-2026) |
| 2026-12-10 | `1.130.84.1020` | `1.130.84.1220` | [Update](https://www.ea.com/games/the-sims/the-sims-4/news/update-12-10-2026) |
| 2026-12-16 | `1.130.87.1020` | `1.130.87.1220` | [Update](https://www.ea.com/games/the-sims/the-sims-4/news/update-12-16-2026) |

All three opened official articles explicitly display these values; December 10
and 16 are PC/Mac fixes, not console updates. The patch article has links to
EA app, Steam and Epic and the [EA help base-game guide](https://help.ea.com/en/articles/the-sims/the-sims-4/base-game-install/)
lists those three PC channels. The [2024 official forum reply](https://forums.ea.com/discussions/the-sims-4-feedback-en/official-news-and-update-site-announced-wrong-version/11259583/)
distinguishes two same-day updates and lists the then-current EA app Windows
and Steam version independently, as users reported stale/wrong patch-note
labels. Thus a news parser cannot establish complete release identity, same
version repacks, latest installation eligibility or publisher distribution.
Do not infer a fingerprint by hashing prose, assuming a suffix value, or
substituting Steam's build ID. This is a genuine published version progression,
not an observed native EA delivery transition.

## Exact 58 catalogue rows

All have required account `Origin`. `Origin`/ `EA`/ `Steam` below indicate
only the retained shop host, not installation source. Sale = exact-name match
to EA's 2022 third-party withdrawal list (previous purchases not automatically
cancelled). EA Play column is the documented PC membership removal or specific
edition replacement, not ownership. Online/edition notes are the verified
scope above; `—` means no matched finding in this audit, **not** proof of an
active service or unchanged version.

| Title | Drova UUID | Shop host | Sale 2022 | EA Play | Online / edition evidence |
| --- | --- | --- | --- | --- | --- |
| A Plague Tale: Innocence (Origin) | `b3b3dfb2-ceed-4781-b68d-088f7dce4c2d` | Origin | Yes | — | — |
| A Way Out (Origin) | `d9673051-89f7-4f0e-a728-02ecdb06b00e` | Origin | — | — | — |
| Anthem™ | `8749f594-bb98-47a2-b894-1064c58f9bc3` | Origin | — | 2025-08-15 | 2026-01-12, online-only game ends |
| AO Tennis 2 | `4502a5fe-2272-4665-a79a-b668a67d6981` | Origin | Yes | — | — |
| Apex Legends (Origin) | `6265462f-4c1b-49e3-8c09-7b9609f2bf27` | Origin | — | — | Switch only 2026-08-04; not PC |
| Batman™: Arkham Origins (Origin) | `5a826412-d327-4639-a2d7-141806eb4a3b` | Origin | Yes | — | 2016-12-04, multiplayer; offline campaign retained (WB) |
| Battlefield 4 (Origin) | `3fb88dee-35ff-47c6-b749-1a6db169cca6` | Origin | — | — | PS3/X360 2024-11-07; not PC |
| Battlefield V (EA) | `f38989e9-40bd-4f00-9d97-f5995bc09850` | Origin | — | — | — |
| Bloodstained Ritual of the Night | `ddfee428-9b6f-41cc-ac12-21c3ad30ebc1` | Origin | Yes | — | — |
| Breathedge (Origin) | `9dd57e4e-c359-4a0e-95db-5337afb999e0` | Origin | Yes | — | — |
| Burnout™ Paradise Remastered (Origin) | `14a9e21f-03bf-4041-85bd-114cd06438a9` | Origin | — | — | 2008 original retirement 2019-08-01; not Remastered |
| Command & Conquer Remastered Collection | `1afe5b90-7100-4afd-883c-01811f864ab2` | Origin | — | — | Different C&C titles only; not Remastered Collection |
| Crysis | `c0820a2f-8859-4784-80d3-855196b1ccc5` | Origin | — | — | 2014-06-30 (PC online) |
| Crysis 2 (Origin) | `e6c39ead-0bdd-42b9-9fff-f23987684ac0` | Origin | — | — | 2014-06-30 (PC); 2018-10-11 multiplayer notice |
| Darksiders III (Origin) | `836bb64b-1a0f-4c5d-986d-a3c5c5642553` | Origin | Yes | — | — |
| Dragon Age™: Inquisition (Origin) | `7aa8acfa-0c16-425b-adf1-45264e8255c9` | Origin | — | — | PS3 only 2026-04-28; not PC |
| Dungeons 3 (Origin) | `b34391d7-678c-425c-88b4-874f1f740440` | Origin | Yes | 2026-12-10 (Pro) | — |
| FIFA 18 | `c6454f8e-58c0-49bd-9506-b3b28d98c148` | Origin | — | 2021-05-06 | 2023-11-06 (PC online) |
| FIFA 19 | `4aceb64f-60a7-475b-acc0-de1f4863e027` | Origin | — | 2021-11-30 | 2023-11-06 (PC online) |
| FIFA 20 | `48bd2f5a-44d3-4f1c-8dd2-3d81d7f01082` | Origin | — | 2022-07-01 | 2023-11-06 (PC online) |
| FIFA 21 (Origin) | `f0bdb12f-2fa7-4eba-8611-1855f9aa0b40` | Origin | — | 2023-05-31 | 2023-11-06 (PC online) |
| FIFA 22 (Origin) | `32ea1dda-0f13-4af2-8ea0-09734b3fc8ac` | None | — | 2024-06-30 | 2024-11-04 (online features) |
| Frostpunk (Origin) | `71e8ea5c-3eee-4c43-8b67-4b2ac9f1a4c5` | Origin | Yes | 2025-03-28 | — |
| Ghost of a Tale (Origin) | `70dd7665-01da-4acb-a8dd-cca4977f9591` | Origin | Yes | 2026-08-13 (Play/Pro) | — |
| GRID Legends (Origin) | `8f56e8f4-1a77-40f9-bb05-f01bbf2f3c70` | Origin | — | — | Consoles only 2026-09-11; not PC |
| It Takes Two (Origin) | `ef0286dd-46df-4474-9ece-f365e41cda6a` | Origin | — | — | — |
| Madden NFL 19 | `674375f2-9970-4fcc-8b80-d621f164d065` | Origin | — | 2021-08-20 | 2023-03-07 (PC online) |
| Madden NFL 20 | `0ae06dab-7162-45ae-b899-7ea39b314a68` | Origin | — | 2022-03-31 | 2024-04-15 (EA app online) |
| Madden NFL 21 | `27bca7c9-47f3-465d-b08e-817a81b3b997` | Origin | — | 2023-02-28 | 2025-06-30 (EA app/Steam online) |
| Mass Effect Andromeda (Origin) | `b0764157-a5c2-4d3c-b5ce-5891db64c571` | Origin | — | — | — |
| Mirror’s Edge: Catalyst (Origin) | `7a776c60-fd46-4d7a-b0f3-adbdae73ec18` | Origin | — | — | 2023-12-08 (EA app/Steam online) |
| Mutant Year Zero: Road to Eden (Origin) | `ea5be909-ab49-4ce3-ac3d-dc8ae5805734` | Origin | Yes | — | — |
| Need for Speed: Hot Pursuit Remastered (Origin) | `4e5406e1-0816-4bcd-bb28-cc0850ff581e` | Origin | — | — | Non-remaster Hot Pursuit membership (Steam only); not this row |
| Need for Speed™ (Origin) | `2f008f28-65c1-41e9-89b8-82e3148c73fe` | Origin | — | — | Online connection required; no exact retirement in cited list |
| Need for Speed™ Heat (Origin) | `55168ab8-dd87-4e29-9b9b-d103808f5f98` | Origin | — | — | — |
| Need for Speed™ Most Wanted (Origin) | `677cb5df-862c-4342-92f7-915b248ba61c` | Origin | — | — | WiiU 2024-04-08 / older title; not this PC build |
| Need for Speed™ Payback (Origin) | `a643f903-29e1-42e1-b67d-2de6eb9d1d94` | Origin | — | — | — |
| Need for Speed™ Rivals (Origin) | `9fdefe0f-e5c0-40ee-9acd-be95ef2d837f` | Steam | — | — | 2025-10-07 (EA app/Steam online) |
| Plants vs. Zombies: Battle for Neighborville (Origin) | `28a60278-d808-4b9a-9be8-ad30ce5ef0b6` | Origin | — | — | Other PvZ titles; not Neighborville |
| Pyre (Origin) | `22e74d13-b7ed-48ee-8f96-c5bf1f92166f` | Origin | Yes | — | — |
| RiME (Origin) | `43471de1-9c64-45d9-8f30-d54a377ca2df` | Origin | Yes | — | — |
| Shadow Tactics: Blades of the Shogun (Origin) | `83440645-37ac-4001-b0fb-572fe1a35743` | Origin | Yes | 2022-09-12 | — |
| STAR WARS Jedi: Fallen Order™ (Origin) | `f3905aaf-185e-418d-85fe-25d3dc17b25b` | Origin | — | — | — |
| STAR WARS™ Battlefront™ (Origin) | `577a81bf-0896-4967-920c-c2dae815541b` | Origin | — | — | Classic 2004 entry not assigned to DICE-era row |
| STAR WARS™ Battlefront™ II (Origin) | `996f579e-1a7f-4d6c-bcce-2c4eec7abaff` | Origin | — | — | Classic 2005 entry not assigned to DICE-era row |
| STAR WARS™: Squadrons (Origin) | `aafca8c2-fd14-4bf2-8cd0-21320849d03a` | EA | — | — | — |
| The Sims 4 (Origin) | `d0b843e5-db98-4d36-a758-bbbfc88ca308` | Origin | — | Edition replacement 2022-10-18 | Legacy Edition 2022-12-12 only; not base |
| The Sinking City (Origin) | `6a73688e-db08-4b69-9253-19d76d60d0c0` | Origin | Yes | 2023-06-21 | — |
| The Solus Project (Origin) | `1ab1d26e-9936-44cd-942f-17a20a8fb5c7` | Origin | Yes | — | — |
| The Surge (Origin) | `e774b2c3-9e8b-42fa-aa16-c8438312edaa` | Origin | Yes | 2022-09-27 | — |
| They Are Billions (Origin) | `12c4c404-84bd-4e57-9ef1-f360ec5d6d39` | Origin | Yes | — | — |
| Titanfall | `c8211efe-1269-4441-9834-4e5870c26591` | Origin | — | 2022-03-01 | New sales discontinued 2021-12-01; historical server statement, no shutdown proof |
| Titanfall 2 (Origin) | `31b5265f-eced-41fc-a978-280a73c18ced` | Origin | — | — | Separate sequel; no Titanfall 1 inference |
| Tropico 6 (Origin) | `173f2be2-5350-4226-b2a0-b0da2e2ccfaf` | Origin | Yes | — | — |
| Unravel (Origin) | `bda53d36-7240-4925-a61c-c9ebff46db74` | Origin | — | — | — |
| Unravel Two (Origin) | `4494a994-e846-42a4-b415-f02ac0203581` | Origin | — | — | — |
| Vampyr (Origin) | `6da4587e-8428-4428-b9ec-7ae910a87f12` | Origin | Yes | — | — |
| Warhammer 40,000: Mechanicus (Origin) | `51872b11-686b-44c5-b2ba-136189314075` | Origin | Yes | — | — |

## Next gate

Do not stage any of these 58 rows based on shop pages, subscription status,
installer-only data, game-news content, or another distribution. Resume a
specific candidate only when a documented anonymous, fixed publisher metadata
source provides exact native Windows offer/content and retail-channel binding
plus a stable comparable build/version marker. Take two bounded readings,
retain only the safe projection, and separate preload/beta/launcher/resource
observations. The Sims 4 and Apex notices are useful follow-up anchors; no
need to repeat the present search solely for identity. If the necessary source
requires a user's account or downloads, leave it held and continue elsewhere.

No direct game/update API requests were made in this audit: source and
identity requirements were not met. The historical paired catalogue sample
was retained, not repeated. The 58 remain uncovered; no census or registry
change. Issue #25 remains open.

## Изменение состава каталога · 2026-12-27 UTC

После полного парного среза (03:49:50–55 и 03:49:55–56 UTC)
`requiredAccount=Origin` встречается в 57 строках вместо прежних 58.
Два дополнительных чтения для установления конкретной разницы
(03:50:10–12 и 03:50:12–14 UTC, HTTP 200, без авторизации и редиректов,
20 с / 2 МиБ) сравнили все 58 сохранённых UUID. В обоих ответах
отсутствует `f3905aaf-185e-418d-85fe-25d3dc17b25b`
(STAR WARS Jedi: Fallen Order, Origin); у остальных 57 прежних UUID
аккаунт по-прежнему Origin. Не установлено, что этот продукт был
перенесён в Steam, снят с продажи или недоступен прежним владельцам.
Это изменение каталога Drova, а не наблюдение установленного клиента
или изменение лицензии. Удалённая строка остаётся исторической записью
аудита; при её возвращении нужна прежняя проверка exact UUID/account.
Нативный EA-источник не допущен. Общее покрытие 19/213, 194 строк без
допуска, уменьшение знаменателя не увеличивает число сопоставлений.

## Сверка 2026-12-28

Две целевые проекции 03:49:27–30 и 03:49:30–31 UTC, HTTP 200 обе,
подтвердили: из прежних 58 UUID сейчас 56 с аккаунтом Origin,
отсутствуют прежний Jedi: Fallen Order и ещё одна строка
Battlefield V (EA), `f38989e9-40bd-4f00-9d97-f5995bc09850`.
UUID отсутствует в полном каталоге, не изменён на другой аккаунт.
Не считать исчезновение подтверждением снятия игры с продажи,
переноса в Steam, состояния лицензии или нового покрытия.
