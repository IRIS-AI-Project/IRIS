import type { ReleaseNote } from "../types";

export default {
  version: "0.10.0-rc.1",
  status: "preview",
  title: "Первый тестовый выпуск Iris на Rust",
  summary: "Текстовый режим без Python и выбор между Iris Pixel, Bloom и работой без аватара.",
  intro: "Начните с текстового чата. Голосовые модели можно установить отдельно в настройках.",
  sections: [
    { kind: "new", title: "Рабочий стол", items: [
      { title: "Bloom", description: "Выберите Bloom, оставьте Iris Pixel или отключите аватар." }
    ] },
    { kind: "improved", title: "Установка", items: [
      { title: "Нативное ядро", description: "Для запуска больше не нужны Python, PyTorch и ChromaDB." }
    ] }
  ],
  note: "Тестовая версия. Перед обновлением сохраните копию профиля."
} satisfies ReleaseNote;
