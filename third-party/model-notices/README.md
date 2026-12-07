# Уведомления моделей

Тексты скопированы из первичных источников без изменения условий.
URL закреплённых источников и SHA-256 записаны в [sources.json](sources.json).
`create_dependency_inventory.py` переносит эти тексты в `licenses/models/`.

- GigaAM — MIT, закреплённый ONNX snapshot.
- Silero VAD — MIT, закреплённый commit репозитория.
- RUAccent — MIT notice из закреплённого TeraTTS snapshot.
- Два закреплённых ONNX-сэмплера TeraTTSv2 — TeraTTSv2 Model License (Open RAIL-M with Commercial Attribution, version 1.0, `TeraTTSv2-LICENSE.txt`) и включённая BigScience Open RAIL-M License (`TeraTTSv2-LICENSE-OPENRAIL.txt`) из коммита `4c3bf2eb99c148cb657af10bd3bf717befb714c8` (`TeraSpace/TeraTTSv2`); веса загружаются пользователем напрямую через Model Manager, RUAccent учитывается отдельно по `RUAccent-MIT.txt`.
- Smart Turn — BSD-2-Clause из закреплённого commit upstream; модельная карточка
  выбранного snapshot также указывает BSD-2-Clause.

Условия использования весов TeraTTSv2 включают ограничения Open RAIL-M и требование видимой коммерческой атрибуции; RUAccent notice остаётся отдельным MIT-уведомлением.
Полный статус поставки — в [учёте компонентов](../../Docs/distribution-components.json).
