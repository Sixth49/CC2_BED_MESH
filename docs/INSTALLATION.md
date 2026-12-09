# Установка

## Готовое приложение

1. Включите на принтере `Settings → Network → LAN Only Mode → ON`.
2. Убедитесь, что компьютер с 64-разрядной Windows 10/11 и принтер находятся в одной локальной сети.
3. Скачайте `CC2-Bed-Mesh.exe` из [последнего релиза](https://github.com/Sixth49/CC2_BED_MESH/releases/latest).
4. Поместите EXE в отдельную папку, в которой разрешена запись, и запустите его.

Python, PyInstaller и дополнительные библиотеки не требуются. Windows может показать SmartScreen, поскольку приложение не имеет цифровой подписи.

Данные создаются рядом с EXE:

```text
dumps/                    Исходные MQTT-записи и метаданные
results/                  Карты, сравнения и экспортированные отчёты
logs/                     Журналы операций
settings.json             Необязательные профили принтеров
measurement_timings.json  Статистика длительности завершённых замеров
```

## Сборка из исходников

Требуются стабильный Rust с toolchain `stable-x86_64-pc-windows-msvc` и Visual Studio Build Tools с рабочей нагрузкой «Разработка классических приложений на C++».

```bat
git clone https://github.com/Sixth49/CC2_BED_MESH.git
cd CC2_BED_MESH\rust
cargo test
cargo build --release
```

Результат: `rust\target\release\cc2-bed-mesh.exe`. Конфигурация `.cargo/config.toml` включает статическую компоновку CRT.

## Обновление

Закройте приложение и замените EXE файлом из нового релиза. Не удаляйте папки `dumps/`, `results/` и файл `settings.json`, если хотите сохранить данные и профили. Проверьте примечания нового релиза перед обновлением.
