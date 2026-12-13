<p>
  <img align="right" src="media/guide/surprise.png" height="84" alt="">
  <a href="../README.md"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="../apps/web/public/brand/iris-wordmark-dark.svg">
    <img src="../apps/web/public/brand/iris-wordmark-light.svg" width="144" alt="Iris">
  </picture></a>
</p>

[Документация](index.md) / [История](index.md#измерения-и-история) / FFmpeg

# TeraTTS и FFmpeg — поставка без лишних действий пользователя

> [!NOTE]
> Архив подготовки 0.9.1. Здесь сохранены решения и проверки на тот момент. [Что вошло в выпуск](../CHANGELOG.md) · [Текущий статус](MILESTONES.md)

Решение подготовки от 20 октября 2026 года: оформление выполняет проект Iris.
Пользователь устанавливает приложение, один раз загружает выбранную голосовую
модель через существующие настройки и разговаривает. Отдельная установка FFmpeg,
поиск лицензий и регистрация у авторов моделей в этот сценарий не входят.
Информация о компонентах доступна по желанию; новых модальных окон при запуске нет.

## TeraTTS: прямая загрузка и условия использования

У [старого репозитория кода](https://github.com/Tera2Space/TeraTTS/blob/main/LICENSE.txt)
есть MIT-текст. Его нельзя автоматически распространить на другой snapshot
кода, ONNX-веса и голосовые референсы TeraTTSv2. В выбранном snapshot общая
лицензия не найдена; отдельное MIT-уведомление RUAccent покрывает свою часть.
В [обсуждении модели](https://huggingface.co/TeraSpace/TeraTTSv2/discussions/1)
этот вопрос уже задан, но отдельного разъяснения автора при проверке не найдено.
Закрытие обсуждения не считается согласием.

Уточнение от 21 октября: загрузка пользователем напрямую из репозитория автора
снимает вопрос включения весов в установщик Iris и раздачи их нашим сервером.
[Условия Hugging Face](https://huggingface.co/terms-of-service) предоставляют
пользователям права на публичный контент в рамках сервисов и функциональности
платформы; отсутствие поля MIT/Apache не означает отсутствия любых разрешений.
[Карточка TeraTTSv2](https://huggingface.co/TeraSpace/TeraTTSv2) прямо описывает
локальное применение модели. Это основания для схемы прямой загрузки.

Уточнение от 22 октября / 10 ноября 2026 года (коммиты
`75983ac96062591d06ecd2ddb2aefb894104bc9e` и
`4c3bf2eb99c148cb657af10bd3bf717befb714c8` в
[`TeraSpace/TeraTTSv2`](https://huggingface.co/TeraSpace/TeraTTSv2)):
автор опубликовал лицензию весов
[`TeraTTSv2-LICENSE.txt`](../third-party/model-notices/TeraTTSv2-LICENSE.txt)
(**TeraTTSv2 Model License — Open RAIL-M with Commercial Attribution, version 1.0**,
идентификатор `terattsv2-openrail-m-commercial-attribution`) и включённую
[`TeraTTSv2-LICENSE-OPENRAIL.txt`](../third-party/model-notices/TeraTTSv2-LICENSE-OPENRAIL.txt)
(**BigScience Open RAIL-M License** от 18 августа 2022 года, с сохранением условий
upstream `Supertone/supertonic`). Раздел 1 лицензии распространяется
на опубликованные веса модели и их ONNX-представления. У всех пяти файлов
из `models/` SHA-256 совпали в [закреплённой ревизии](https://huggingface.co/TeraSpace/TeraTTSv2/tree/f05ea799094571a3553904a555df3834fb0b963b/models),
[ревизии с лицензией](https://huggingface.co/TeraSpace/TeraTTSv2/tree/4c3bf2eb99c148cb657af10bd3bf717befb714c8/models)
и [каталоге Iris](../apps/backend/app/model_manager/catalog.json).

### Пофайловая сверка

| Файлы | Вывод проверки |
| :--- | :--- |
| [`duration_predictor.onnx`](https://huggingface.co/TeraSpace/TeraTTSv2/blob/4c3bf2eb99c148cb657af10bd3bf717befb714c8/models/duration_predictor.onnx), [`text_encoder.onnx`](https://huggingface.co/TeraSpace/TeraTTSv2/blob/4c3bf2eb99c148cb657af10bd3bf717befb714c8/models/text_encoder.onnx), [`vocoder.onnx`](https://huggingface.co/TeraSpace/TeraTTSv2/blob/4c3bf2eb99c148cb657af10bd3bf717befb714c8/models/vocoder.onnx) | Подтверждено для трёх ONNX с весами модели по разделу 1 той же [лицензии](https://huggingface.co/TeraSpace/TeraTTSv2/blob/4c3bf2eb99c148cb657af10bd3bf717befb714c8/LICENSE), что и для двух сэмплеров. |
| `configuration_teratts.py`, `modeling_teratts.py`, `teratts.py`, `config.json`, `unicode_indexer.json` | Файлы совпадают с каталогом и обеими ревизиями. История связывает код с [коммитом интерфейса](https://huggingface.co/TeraSpace/TeraTTSv2/commit/e9a0c6d310dbcea061b002a73092b77b628781d2) и [реализацией ONNX Runtime](https://huggingface.co/TeraSpace/TeraTTSv2/commit/f05ea799094571a3553904a555df3834fb0b963b). Приложенный [Open RAIL-M](https://huggingface.co/TeraSpace/TeraTTSv2/blob/4c3bf2eb99c148cb657af10bd3bf717befb714c8/LICENSE-OPENRAIL) описывает Complementary Material. Нужно подтверждение, что точные файлы TeraSpace входят в эту область либо имеют отдельную лицензию. |
| [`teratts_ruaccent.py`](https://huggingface.co/TeraSpace/TeraTTSv2/blob/4c3bf2eb99c148cb657af10bd3bf717befb714c8/teratts_ruaccent.py) | Подтверждена отдельная MIT-лицензия для адаптации RUAccent по заголовку модуля и [RUACCENT_NOTICE.txt](https://huggingface.co/TeraSpace/TeraTTSv2/blob/4c3bf2eb99c148cb657af10bd3bf717befb714c8/RUACCENT_NOTICE.txt). |
| [`ru_f1/style_dp.npy`](https://huggingface.co/TeraSpace/TeraTTSv2/blob/4c3bf2eb99c148cb657af10bd3bf717befb714c8/styles/ru_f1/style_dp.npy), [`ru_f1/style_ttl.npy`](https://huggingface.co/TeraSpace/TeraTTSv2/blob/4c3bf2eb99c148cb657af10bd3bf717befb714c8/styles/ru_f1/style_ttl.npy) | Хеши совпадают с каталогом и обеими ревизиями. [История замены стилей](https://huggingface.co/TeraSpace/TeraTTSv2/commit/f2fe7cdb1fe0422ba3e45cab9826d299421c16ea) указывает набор clean-25s style_flacs. 12 декабря владелец Iris сообщил, что разработчик TeraTTSv2 подтвердил референс `ru_f1`. Текст подтверждения и данные о происхождении записи в материалах выпуска отсутствуют. Упоминание датасета обучения в [карточке модели](https://huggingface.co/TeraSpace/TeraTTSv2/blob/4c3bf2eb99c148cb657af10bd3bf717befb714c8/README.md) не связывает его с этими двумя файлами. |

Лицензия этих весов разрешает локальный инференс и использование для некоммерческих и
коммерческих задач без лицензионных сборов и роялти при соблюдении ограничений
BigScience Open RAIL-M, сохранении обоих файлов лицензии и (для коммерческих
продуктов/сервисов) видимой атрибуции в публичном описании продукта:
`Text-to-speech powered by TeraTTSv2 by TeraSpace.` со ссылкой на
`https://huggingface.co/TeraSpace/TeraTTSv2`. RUAccent остаётся под отдельной
лицензией MIT (`RUACCENT_NOTICE.txt` /
[`RUAccent-MIT.txt`](../third-party/model-notices/RUAccent-MIT.txt)).

В EXE входят интеграция Iris, каталог Model Manager и лицензионные уведомления.
Проверенный локальный EXE из `target/release` содержит оба текста лицензии
TeraTTSv2 и MIT RUAccent. После установки Model Manager скачивает все 65 файлов
снапшота напрямую с Hugging Face, включая веса, код и референсы.

### Реализация от 21 октября

[Краткий итог и границы проверки](tts-direct-download-result.md).

- Существующая кнопка загрузки получает файлы напрямую из закреплённого snapshot
  автора на Hugging Face; каждый файл проверяется по SHA-256. Папка — выбранное
  пользователем хранилище моделей. Наш сервер или зеркало не участвуют.
- В карточке доступны необязательные ссылки «Источник модели» и «Условия
  использования». Новых окон при запуске и отдельного лицензионного шага нет.
- Перед упаковкой Tauri проверяются ресурсы ядра, аватара и legal; проверка
  останавливает сборку при наличии TeraTTS snapshot/кэша или известных весов,
  в том числе переименованных. Повторная проверка охватывает весь AppOnly-каталог.
- Документы и RUAccent notice приходят вместе с моделью. Проверка конкретных
  условий использования остаётся задачей проекта; статус разрешения на публичный
  выпуск автоматически не меняется.

## FFmpeg: оформить свою сборку и материалы к ней

Отдельное разрешение у авторов для обычной LGPL-сборки не нужно получать,
если выполнены условия её лицензии. [Рекомендации FFmpeg](https://ffmpeg.org/legal.html)
включают динамическую линковку, соответствующие исходники, описание сборки,
тексты лицензий и информацию о компоненте. Условия дополнительных кодеков
проверяются отдельно.

У исходного wheel PyAV 18 с PyPI FFmpeg сообщает версию **8.1.2** и LGPLv3+, но также
включает x264/x265. В [рецепте upstream](https://github.com/PyAV-Org/pyav-ffmpeg/blob/8.1.2-1/patches/ffmpeg.patch)
меняется их классификация в configure. Одна строка library license не заменяет
проверку всех включённых компонентов; например, [x265 имеет свои условия](https://x265.readthedocs.io/en/master/introduction.html#licensing).

Выбран путь с меньшим составом: собрать FFmpeg из неизменённого upstream без
GPL/nonfree и внешних x264/x265, с shared DLL; отключить автоматический подбор
необязательных библиотек. Сохранить нужные декодеры аудио, resampling и atempo,
затем собрать совместимый PyAV wheel. Это задача сборочной машины Iris.

[Профиль подготовлен](../third-party/ffmpeg/profile.json). Исходный архив 8.1.2
проверен по SHA-256 из закреплённого upstream-рецепта. Полные тексты лицензий
сохранены. Рецепт Windows x64 и контрольная сумма wheel описаны в
[порядке сборки FFmpeg для Iris](../third-party/ffmpeg/README.md).

## Что автоматизировано сейчас

- Генератор notices копирует полные лицензии FFmpeg и записывает версию/конфигурацию.
- Релизная подготовка Python проверяет SHA-256 wheel PyAV, передаёт pip прямую
  ссылку на архив и сверяет установленные `.dll` и `.pyd` с ним.
- `check_ffmpeg_profile.py --strict` записывает хеши DLL и отклоняет
  неподходящий профиль для AppOnly и NSIS.
- Ресурсы лицензий подготавливаются и для AppOnly, и для NSIS. В NSIS они
  направляются в `legal/`; фактическая установка ещё подлежит проверке.
- Эти проверки выполняются во время сборки, а не при запуске Iris.

## Завершить на сборочной машине перед выпуском

Локальный комплект FFmpeg, PyAV и libwinpthread подготовлен и проверен.
Имя архива и SHA-256 записаны в [реестре поставки](distribution-components.json).

1. Связать закреплённый wheel и комплект исходников с контрольными суммами
   итогового кандидата.
2. Зафиксировать результаты проверки форматов аудио, потоковой нормализации и
   atempo. Пройти проверку настоящего голоса.
3. Приложить точные исходники и инструкции отдельным архивом к тому же GitHub
   Release; в notices/информации приложения дать ссылку на этот архив.
   Обычному пользователю не требуется его скачивать.
4. Добавить спокойную ссылку «Лицензии и компоненты» в сведения о приложении,
   сохранив тексты и нужные права пользователя. Сам текст notices не заменяет
   выполнения остальных условий LGPL.
5. Проверить присутствие материалов после установки NSIS и сохранить решение.

- Подтверждение лицензии TeraTTSv2 касается пяти закреплённых ONNX-файлов весов.
  Открытые вопросы по остальным файлам TeraTTSv2 и поставке FFmpeg отражены
  в [реестре компонентов](distribution-components.json).

<a href="index.md"><img src="media/guide/nav/index-adda7.png" width="118" alt="Все разделы"></a>
<a href="../CHANGELOG.md"><img src="media/guide/nav/changelog-0de73.png" width="170" alt="История изменений"></a>
