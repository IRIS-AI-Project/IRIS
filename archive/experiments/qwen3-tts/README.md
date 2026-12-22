# Архив эксперимента Qwen3-TTS

Этот каталог хранит скрипты завершённого эксперимента по оценке `Qwen3-TTS`.
Эксперимент **не входит** в активный стек Iris, установщик, зависимости `.venv`
или штатные проверки. Основным TTS в продукте остаётся **TeraTTSv2** (`ru_f1`).

## Содержимое

- `benchmark_qwen_tts.py` — прогон оценки 100 сегментов
- `qwen_tts_worker.py` — изолированный JSON-lines воркер (требует отдельное CUDA-окружение)
- `benchmark_llama_tts_qwen.ps1` — PowerShell-скрипт сравнения через llama-tts
- `analyze_qwen3_tts_reference_benchmark.py` — анализ разборчивости и формы сигнала
- `build_qwen3_tts_reference_listen.py` — локальная страница прослушивания
- `qwen3_tts_reference_cases.json` — тестовые фразы
- `trim_qwen_tts_tail.py` — обрезка тишины/хвостов WAV

Подробная методика и ограничения зафиксированы в
[`Docs/archive/qwen-tts-quality-gate.md`](../../../Docs/archive/qwen-tts-quality-gate.md).

## Изолированный запуск

Для повторного запуска потребуется отдельное CUDA-окружение с `qwen-tts` и
собственный разрешённый голосовой образец с точной расшифровкой:

```powershell
$qwenPython = 'C:\path\to\qwen-env\Scripts\python.exe'
$referenceWav = 'C:\path\to\approved-reference.wav'
& $qwenPython archive/experiments/qwen3-tts/benchmark_qwen_tts.py `
  --python $qwenPython --reference-wav $referenceWav `
  --reference-text 'ТОЧНАЯ РАСШИФРОВКА ВАШЕГО ОБРАЗЦА'
```
