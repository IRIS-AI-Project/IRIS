<p>
  <img align="right" src="../media/guide/held.png" height="84" alt="">
  <a href="../../README.md"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="../../apps/web/public/brand/iris-wordmark-dark.svg">
    <img src="../../apps/web/public/brand/iris-wordmark-light.svg" width="144" alt="Iris">
  </picture></a>
</p>

[Документация](../index.md) / [Архив](README.md) / Unity

# Раздельная сборка Iris и закрытого аватара

Решение от 24 октября 2026 года: `IRIS-AI-Project/IRIS` остаётся публичным.
Публичный профиль приложения по умолчанию использует 2D-кадры и собирается
без Unity Player. Для отдельного профиля `3D` Unity собирается закрыто, а
публичная сборка принимает готовый Player. Установщик и публикация EXE
добавляются позднее.

## Репозитории и границы

| Место | Содержимое |
| :--- | :--- |
| [IRIS-AI-Project/IRIS](https://github.com/IRIS-AI-Project/IRIS) | Код приложения и Unity, сцена с сохранёнными GUID, инструменты импорта и проверки, открытый workflow сборки приложения |
| `Gogowski/NeuroAsist-avatar-private` (private) | VRM, ограниченные анимации и производные данные, `assets-manifest.json`, workflow Unity |
| Между сборками | Только `iris-avatar-windows.zip`: готовый Player и манифест файлов |
| У пользователя | В будущем один EXE-установщик из публичного GitHub Releases |

Закрытый репозиторий создан в аккаунте владельца `Gogowski`; для `bad1and`
отправлено приглашение с правом записи. Нынешний публичный репозиторий
не переименовывается и не переводится в private. Рабочая ветка — `v0.9.1`,
версия приложения — `0.9.1`.

## Как работает сборка

1. В закрытом репозитории вручную запускается `Build private Iris Unity Player`
   с **полным SHA проверенного публичного commit**. Код берётся из публичного
   репозитория, а материалы — из закрытого. Две копии кода не сопровождаются.
2. Публичные исходники проверяются на отсутствие модели. До импорта записываются
   SHA commit и digest входных файлов Unity, протокола и инструмента поставки.
3. `avatar_assets.py import-private` проверяет все хеши входных материалов
   до копирования. Существующие файлы проекта не перезаписываются.
4. Unity 2022.3.62f3 собирает Windows Player. Пакет содержит только EXE, DLL,
   штатные ресурсы Unity и манифест. VRM, FBX, Unity Library/Temp, сцена и
   самостоятельные исходные ассеты не допускаются.
5. Публичный `Build Windows application candidate` получает проверенный SHA
   исходников и собирает профиль 2D из кадров приложения. Он не скачивает
   Player из закрытого репозитория.
6. Для отдельной 3D-сборки `build-desktop-release.ps1` принимает архив Player
   с независимо проверенным SHA-256 и включает ресурс только при явном
   `-AvatarProfile 3D`. AppOnly создаёт каталог с Iris.exe, ядром, notices
   и манифестом; NSIS и публикация Release не запускаются.

Digest Unity позволяет после сборки компонента добавлять документацию и
прикладные изменения, сохраняя совместимость Player. Изменение исходников
Unity или протокола требует новой сборки компонента. Для 3D-профиля хеш
архива должен быть получен из доверенного результата закрытой сборки; хеш из
самого скачанного архива не является независимой проверкой.

## Доступы GitHub Actions

- Unity runner: только закрытый репозиторий, метки `self-hosted`, `Windows`,
  `iris-avatar-private`; установленный и лицензированный Unity Editor.
- Workflow Unity запускается вручную и только в private repository.
  Публичные PR на этом runner не исполняются.
- Публичный workflow профиля 2D не скачивает артефакты из закрытого репозитория
  и не требует токена к нему. Архив Player нужен только для отдельной сборки
  профиля 3D и передаётся по проверенной локальной процедуре.
- Точка ручного запуска workflow должна находиться в default branch GitHub.
  В старом `main` сохраняется только такой вход; сам код приложения workflow
  получает по переданному полному SHA, например из `v0.9.1`.
- Новый artifact имеет срок хранения 30 дней. Для будущего релиза нужно отдельно
  закрепить долговременный компонент; истёкший Actions artifact не считать
  архивом выпуска.

Шаблон закрытого workflow открыт в
[`archive/unity/build-support/avatar-private/build-unity.yml`](../../archive/unity/build-support/avatar-private/build-unity.yml).

## Локальные команды

В новом чистом checkout публичных исходников:

```powershell
python scripts/avatar_assets.py check-public
python scripts/avatar_assets.py record-source --output build/avatar-source.json
python scripts/avatar_assets.py import-private --private D:\path\NeuroAsist-avatar-private
$env:NEUROASIST_UNITY_EDITOR = 'D:\unt\2022.3.62f3\Editor\Unity.exe'
.\apps\avatar-unity\scripts\build-windows.ps1
python scripts/avatar_assets.py package-player `
  --player apps/avatar-unity/Builds/NeuroAsistAvatar `
  --source-record build/avatar-source.json --archive build/iris-avatar-windows.zip
```

Сборка приложения с Unity Player в профиле 3D:

```powershell
.\scripts\build-preinstaller-app.ps1 -AvatarProfile 3D -RequireCleanWorktree `
  -AvatarPackage D:\delivery\iris-avatar-windows.zip `
  -AvatarPackageSha256 '<SHA-256 из доверенной закрытой сборки>' `
  -ArtifactDirectory artifacts\candidate
```

Для локальных команд необходимы окружение проекта и зависимости сборки.
Импорт частных материалов выполняется в отдельном checkout. Старая рабочая
папка с уже существующими ресурсами остаётся пригодной для разработки;
её файлы инструмент импорта не заменяет.

`build-desktop-release.ps1` формирует resource mapping Tauri отдельным override.
Обычный `tauri build` сам по себе не добавляет Player в production bundle.
При передаче пакета сохраняется `avatar-component.json`: версия, исходный
commit, digest Unity, хеш архива и полный перечень файлов.

## Очистка прежней истории

24 октября очистка обычных веток применена. В свежем clone исключённые
ресурсы отсутствуют во всей доступной истории веток. Старые PR refs GitHub
всё ещё требуют отдельного решения владельца и GitHub Support.
[Результат и инструкция второму разработчику](avatar-distribution-result-2026-10-24.md).

Одновременно сохранить старые SHA всех commits и удалить из них VRM невозможно.
Выбран согласованный переход: отдельный mirror, резервная копия, фильтрация,
проверка сохранности остальных файлов и затем обновление существующих refs.
Адрес, публичность, issues и stars репозитория сохраняются.

[`prepare_avatar_history.py`](../../archive/unity/scripts/prepare_avatar_history.py) не имеет
операций push. Он требует отдельный bare mirror, сохраняет Git bundle,
old/new mapping и удаляет частные данные по blob ID и известным каталогам.
Это охватывает переименованные копии модели. Глобальные фильтры `*.vrm` и
`*.gltf` не используются: они могут удалить каталоги кода `com.vrmc.vrm`
и `com.vrmc.gltf`. После фильтрации сверяются mode/type/blob всех остальных
файлов на вершинах веток и PR refs.

Локальные незакоммиченные изменения сохраняются отдельно. Они не включаются
автоматически в коммит инфраструктуры. Старую рабочую папку нельзя затем
пушить поверх очищенной истории: изменения переносятся в свежий clone.
Обновление удалённых веток выполняется с проверкой исходных SHA (lease),
без `git push --mirror` и без записи в `refs/pull/*`.

**Граница GitHub:** PR refs доступны только для чтения; чужие forks/clones
и кэшированные ссылки на старые SHA не очищаются обычным force push.
Их проверка и обращение владельца к GitHub Support — отдельная часть перехода.
Нельзя объявлять модель полностью недоступной, пока эти пути не закрыты.
Support не обещает удалять любые материалы по процедуре удаления секретов.
[Документация GitHub](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/removing-sensitive-data-from-a-repository).

**Уточнение владельца от 24 октября:** остаточный доступ через старые PR refs
принят и не блокирует работу над установщиком или его выпуск. Обращение
в Support и дополнительная очистка истории в текущий объём не входят.
Сохраняется требование исключать исходные материалы из новых публичных файлов
и поставки. Подготовка установщика описана в [порядке выпуска](../release-runbook.md).

## Проверки и оставшийся этап

- Проверки исходников работают по отслеживаемым файлам: игнорируемая локальная
  модель допустима, отслеживаемая модель или GLB с другим именем — нарушение.
- Проверяются имена ZIP, дубликаты и коллизии регистра, пути Windows,
  выход из каталога, ссылки, полный перечень и хеши файлов.
- Ошибочный пакет не заменяет существующий Player; установка идёт в новый
  каталог и завершается только после полной проверки.
- Перед NSIS и в каталоге AppOnly отклоняются исходные модели, в том числе
  переименованные GLB. В установленную поставку входят notices и credit Kado.
- Готовность всего установщика не следует из проверки Unity. Открытые условия
  TTS/FFmpeg, лицензии, установленный состав и поведение Windows принимаются
  отдельно по [проверкам выпуска](../release-checklist.md).

Автор модели указан как Kado / 柾木門 (@masakikado). По уточнению владельца
возражение относится к раздаче исходного VRM. Apache-2.0 на код не заменяет
условия модели. Упаковка усложняет извлечение; дополнительное шифрование
и обещание абсолютной неизвлекаемости в эту основу не входят.

<a href="../../THIRD_PARTY_ASSETS.md"><img src="../media/guide/nav/thirdpartyassets-8f392.png" width="189" alt="Сторонние материалы"></a>
<a href="../release-runbook.md"><img src="../media/guide/nav/release-runbook-66de4.png" width="153" alt="Порядок выпуска"></a>
