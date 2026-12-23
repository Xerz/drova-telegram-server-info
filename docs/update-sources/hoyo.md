# HoYoPlay Global · ветки и Petit Planet

Refs #25. Проверка публичных метаданных Windows, без запуска клиента,
рабочих БД или рассылки. **Покрытие не изменилось**: три точных игры
каталога в основном реестре, HI3 Global без совпадающей строки каталога;
Petit Planet остаётся непокрытым.

## Воспроизводимый результат

Официальный фиксированный endpoint текущего адаптера:
`GET https://sg-hyp-api.hoyoverse.com/hyp/hyp-connect/api/getGameBranches?launcher_id=VYTpXlbWo8`.
Два чтения с отдельными клиентами, без общего кеша, 20 с, 2 МиБ,
без перенаправлений, без перехода по ссылкам ответа. Отбираем единственный
точный game.id; `main.tag` и `pre_download.tag` показываем отдельно.
Тег ветки не является идентификатором сборки Sophon.

| Объект | ID игры HoYoPlay | Drova productId (account hoYoverse) | main.tag | pre_download.tag |
| --- | --- | --- | --- | --- |
| Genshin Impact | gopR6Cufr3 | b05acb00-93ab-4b6d-ab6c-792f72e43665 | 7.3.0 | — |
| Honkai: Star Rail | 4ziysqXOQ8 | 5e3c271e-da2a-4898-a420-9b49d74f2695 | 4.8.0 | — |
| Zenless Zone Zero | U5hbdsT9W7 | 0864eddb-d20d-437d-a322-329ccda51ad0 | 3.4.0 | — |
| Honkai Impact 3rd Global | 5TIVvvcwtM | отсутствует подходящая строка | 9.1.0 | 9.2.0 |

2026-12-23 03:48:57 и 03:49:03 UTC: независимое ограниченное чтение
HTTPS, оба ответа HTTP 200 и проекции совпали. «—» означает: отсутствует
подходящий непустой тег предзагрузки. Другие ID с biz bh3_global не
подменяют 5TIVvvcwtM. Для HSR дополнительно имеется пара предрелизных
чтений от 2026-12-22 04:55:20 / 04:55:24 UTC:
main 4.7.0, pre_download 4.8.0. Наблюдается переход **тега основной
ветки** на 4.8.0; это не подтверждение установленной Windows-сборки.
[Официальное объявление](https://www.hoyolab.com/article/47893861)
планировало окончание работ к 03:00 UTC 23 декабря. Независимое
подтверждение фактического завершения не найдено в момент проверки.

## Petit Planet: точная привязка, пока без отпечатка сборки

[FAQ издателя](https://planet.hoyoverse.com/en-us/news/detail/167464)
отличает официальный Windows-клиент HoYoPlay от прежних тестовых клиентов;
[публикация издателя](https://www.hoyolab.com/article/47798202) сообщает,
что игра доступна. Два чтения публичного каталога Drova 03:49:07 /
03:49:12 UTC: productId `47819193-0f70-4ec0-99e4-197de14931a0`,
точный account `hoYoverse` и официальный сайт planet.hoyoverse.com.
Всего 1 000 записей, 787 Steam, 213 вне Steam, 18 точных совпадений
с реестром, 195 строк для разбора.

- `getGameBranches`, 03:49:32 / 03:49:39 UTC: две совпадающие проекции
  `viiywh5G2H`, biz `hyg_global`, main 1.0.0, без тега предзагрузки.
- `getGames?launcher_id=VYTpXlbWo8&language=en-us` на том же официальном
  API, 03:49:51 / 03:49:56 UTC: оба HTTP 200, единственная запись с
  указанными game.id, biz и display.name Petit Planet.
- `getGamePackages?launcher_id=VYTpXlbWo8&language=en-us` там же,
  03:50:08 / 03:50:12 UTC: оба HTTP 200, но в массиве game_packages
  нет записи для этого game.id. Нельзя считать отсутствие пакета
  ни отсутствием обновления, ни доказательством отказа доступа.

Пока не подтверждён стабильный Windows-отпечаток. Не регистрируем
даже выключенную запись в public_registry: требуется отдельно доказать
публичный способ наблюдения сборки, в том числе перепубликацию той же
версии. Не искали и не использовали параметры доступа/delivery,
не выполняли второй запрос Sophon, не сохраняли тела или URL пакетов.
Просмотр getGamePackages выше ограничен наличием точного game.id.

## Запуск

```sh
cd rust-watcher
cargo run --locked --example probe_hoyo -- --live hsr
cargo run --locked --example probe_hoyo -- --live petit-planet
cargo test --locked --all-targets
```

Другие фиксированные цели: genshin, zzz, hi3-global. Без --live пробник
выходит с кодом 2. Пробник использует общий селектор текущего адаптера;
запрашивает только branch metadata, а для Petit Planet также проверяет
публичную идентичность и наличие строки package metadata. Совпадение
Tag не заменяет build_id: вывод всегда содержит build_fingerprint=unmeasured.
Синтетические проверки отделяют preload, отклоняют дубликаты/чужой ID
и нечисловые версии. Текущий рабочий алгоритм ветка → Sophon,
формат fingerprint, реестр, покрытие и конфигурация не изменены.

В этой облачной среде Rust-пробник для HSR (03:51:23 UTC) и Petit
Planet (03:51:25 UTC) вернул upstream_unavailable в обеих попытках.
Причина не установлена. Положительные чтения выше получены отдельным
ограниченным HTTPS-клиентом Python; Rust live-проверка не подтверждена.
