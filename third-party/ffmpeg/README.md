# FFmpeg для Iris

[profile.json](profile.json) задаёт профиль оригинального FFmpeg 8.1.2.
Флаги исключают GPL/nonfree, x264/x265 и автоматическое подключение
необязательных библиотек. [windows-x64-wheel.json](windows-x64-wheel.json)
закрепляет конкретный архив PyAV, который используют AppOnly и NSIS.

Исходный архив и SHA-256 взяты из закреплённого upstream-рецепта. Полные
лицензионные тексты извлечены из проверенного архива без изменения;
[sources.json](notices/sources.json) фиксирует происхождение и хеши.
Генератор notices копирует их в поставку. Наличие текста GPL рядом с LGPL
не означает, что GPL-компоненты включены или одобрены.

## Исходники и инструменты Windows x64

Распакуйте `ffmpeg-8.1.2.tar.xz` из `profile.json` и sdist PyAV из поля
`pyav_source` lock-файла в отдельный рабочий каталог. Сверьте SHA-256 обоих
архивов перед распаковкой. Используйте исходники без патчей.
В wheel также входит `libwinpthread-1.dll` из MSYS2 UCRT64. Версия пакета,
хеши бинарного и исходного архивов и текст лицензии зафиксированы в
[notices/sources.json](notices/sources.json).

- FFmpeg — MSYS2 UCRT64, GCC 16.2.0 (`16.2.0-7`), GNU binutils 2.47.20260726,
  NASM 3.02, GNU Make 4.4.1.
- PyAV — CPython 3.12.1 x64, MSVC 14.44.35207, Windows SDK 10.0.26100.0,
  setuptools 82.0.1, Cython 3.1.4, delvewheel 1.10.0 и pefile 2024.8.26.

В MSYS2 UCRT64 из рабочего каталога с распакованным `ffmpeg-8.1.2`:

```bash
export PATH=/ucrt64/bin:/usr/bin
root="$PWD"
mkdir ffmpeg-obj-ucrt
cd ffmpeg-obj-ucrt
../ffmpeg-8.1.2/configure --arch=x86_64 --target-os=mingw32 --prefix="$root/ffmpeg-prefix" \
  --disable-static --enable-shared --disable-gpl --disable-nonfree --disable-version3 \
  --disable-autodetect --disable-libx264 --disable-libx265 --disable-programs --disable-doc --disable-network
make -j12
make install
```

В PowerShell из того же каталога. `$bootstrapPython` — полный путь к CPython
3.12.1 x64, `$ucrtBin` — полный путь к `ucrt64\bin` этой установки MSYS2:

```powershell
$builder = (Get-Location).Path
$ffmpegPrefix = Join-Path $builder 'ffmpeg-prefix'
$wheelPython = Join-Path $builder 'wheel-venv/Scripts/python.exe'
$rawDist = Join-Path $builder 'wheel-raw'
$dist = Join-Path $builder 'wheel'
& $bootstrapPython -m venv (Join-Path $builder 'wheel-venv')
& $wheelPython -m pip install setuptools==82.0.1 Cython==3.1.4 delvewheel==1.10.0 pefile==2024.8.26
Copy-Item -Path "$ffmpegPrefix/bin/*.lib" -Destination "$ffmpegPrefix/lib/"
Push-Location 'av-18.0.0'
& $wheelPython -B setup.py "--ffmpeg-dir=$ffmpegPrefix" build_ext --parallel=8 bdist_wheel --build-number 1iris --dist-dir $rawDist
Pop-Location
$rawWheel = Join-Path $rawDist 'av-18.0.0-1iris-cp311-abi3-win_amd64.whl'
& $wheelPython -B -m delvewheel repair --add-path "$ffmpegPrefix/bin;$ucrtBin" --wheel-dir $dist $rawWheel
Get-FileHash -LiteralPath (Join-Path $dist (Split-Path -Leaf $rawWheel)) -Algorithm SHA256
```

Сохраните проверенный wheel как отдельный артефакт сборки. Его хеш относится к
конкретному архиву. При пересборке проверьте новый архив и согласуйте обновление
lock-файла, если хеш изменится.

## Контроль перед упаковкой

Передайте закреплённый wheel через `-PyAVWheelPath` или положите его под
именем из lock-файла в `build/release-wheels/`. `prepare-release-python.ps1`
пересоздаёт то же `build/release-venv`, из которого PyInstaller собирает ядро.
Он передаёт pip прямое требование с SHA-256, сверяет запись об архиве в
`direct_url.json` и сравнивает установленные `.dll` и `.pyd` с архивом.

```powershell
.\scripts\prepare-release-python.ps1
& .\build\release-venv\Scripts\python.exe .\scripts\check_ffmpeg_profile.py --strict --output artifacts/ffmpeg-profile.json
& .\build\release-venv\Scripts\python.exe .\scripts\check_release_audio.py --fixture-dir artifacts/audio-fixtures
```

Для аудиопроверки нужны `sample.wav`, `sample.mp3`, `sample.flac`, `sample.ogg`
(Vorbis), `sample.webm` (Opus) и `sample.m4a` (AAC). Их можно сгенерировать
из одного тестового сигнала отдельным FFmpeg CLI с этими энкодерами:

```powershell
$fixtures = (New-Item -ItemType Directory -Force artifacts/audio-fixtures).FullName
ffmpeg -hide_banner -loglevel error -nostdin -f lavfi -i 'sine=frequency=440:sample_rate=48000:duration=0.25' `
  -c:a pcm_s16le (Join-Path $fixtures 'sample.wav') -c:a libmp3lame (Join-Path $fixtures 'sample.mp3') `
  -c:a flac (Join-Path $fixtures 'sample.flac') -c:a libvorbis (Join-Path $fixtures 'sample.ogg') `
  -c:a libopus (Join-Path $fixtures 'sample.webm') -c:a aac (Join-Path $fixtures 'sample.m4a')
```

Для публикации подготовьте точные исходники и инструкции к тому же Release.
Проверки настоящего голоса, состава установленного приложения и условий
распространения описаны в [плане поставки](../../Docs/tts-ffmpeg-delivery.md).
