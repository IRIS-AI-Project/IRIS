# Legacy Python Backend (`apps/backend`)

> [!NOTE]
> Штатный backend Iris 0.10.0 — нативное Rust-ядро [`apps/iris-core`](../iris-core/).
> Каталог `apps/backend/` временно сохранён **вне штатного пути выполнения**
> как средство сравнения паритета, диагностики и отката миграции.

## Когда используется

- **Сравнение и диагностика:** контрактные и паритетные тесты (`scripts/check_iris_rust_core.py`, `scripts/check_iris_rust_text.py`, `scripts/check_iris_models.py`, `pytest`).
- **Откат в Tauri:** явный запуск с переменной окружения:
  ```powershell
  $env:NEUROASIST_BACKEND = 'python'
  ```
- **Прямой запуск для разработки/диагностики:**
  ```powershell
  .venv\Scripts\python.exe -m uvicorn apps.backend.main:app --host 127.0.0.1 --port 8000
  ```

Не добавляйте новую продуктовую функциональность только в `apps/backend/`.
Исключение Python-sidecar и PyInstaller из штатной сборки запланировано на этап 5
миграции — см. [`Docs/iris-rust-migration.md`](../../Docs/iris-rust-migration.md).
