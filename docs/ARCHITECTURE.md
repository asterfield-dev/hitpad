# Устройство kvak

Саундпад: звуки по нажатию слышны и вам, и собеседникам в Discord, игре или
звонке. Цели по порядку: мало памяти, мгновенный запуск звука, понятный экран.

## Крейты

| Крейт | Что делает | Зависит от |
|---|---|---|
| `kvak-dsp` | LUFS, ресемплер, даккинг, лимитер, мосты, очереди | ни от чего |
| `kvak-library` | модель данных, импорт файлов, хранение на диске | dsp, symphonia, serde |
| `kvak-engine` | устройства, микшер, голоса, поток чтения с диска | dsp, cpal |
| `kvak-platform` | виртуальный микрофон, клавиши, автозапуск, один экземпляр, CLI | ОС |
| `kvak-driver` | виртуальный микрофон для macOS (HAL-плагин, cdylib) | ОС |
| `kvak` (app) | окно на Slint и контроллер, который всё связывает | все выше |

`library`, `engine`, `platform` не знают друг о друге. Связывает их только `app`.

## Правила

- В аудиопотоке нельзя: выделять и освобождать память, брать блокировки, писать
  в лог, паниковать. Отработавшие объекты уезжают в поток `kvak-io` и умирают там.
- Внутри одна частота: 48 кГц, `f32`, стерео с чередованием каналов.
- Частоту и формат чужих устройств не меняем: подстраиваемся ресемплером.
- Новая зависимость должна окупаться. Сначала std, потом свой код на 100 строк,
  потом крейт с отключёнными лишними фичами.
- Комментарий объясняет «почему». Комментарии и тексты на русском, имена на английском.
- `cargo clippy --all-targets` без предупреждений, `cargo fmt`.

## Путь звука

```
файл mp3/ogg/opus/m4a/mp4... --импорт--> sounds/<id>.wav (48 кГц, i16, 1–2 канала)

sounds/<id>.wav --kvak-io--> очередь голоса --+
                                              |        +--> громкость «Мне» ---------> лимитер -> мост -> наушники
                                   голоса ----+--шина--+
                                              |        +--> даккинг -> «Собеседникам» -+-> лимитер -> виртуальный микрофон
микрофон --мост--> усиление --+--> детектор речи                                      |
                              +--------------------------------------------------------+
```

Микшер работает в колбэке ведущего устройства. Ведущее: виртуальный выход, если
он есть (так задержка голоса минимальна), иначе наушники. Остальные устройства
подключены через `kvak_dsp::bridge`, который гасит расхождение часов.

Файл целиком в память не читается. `kvak-io` держит на голос очередь примерно на
0,3 с (i16) и дочитывает её. Первую порцию он читает до запуска голоса, поэтому
звук стартует в ближайшем колбэке.

## Контракт `kvak-engine`

```rust
pub struct EngineConfig { pub mic: DeviceChoice, pub monitor: DeviceChoice, pub virtual_out: VirtualOut, pub mix: MixParams }
pub enum DeviceChoice { Default, Id(String), Off }          // Id: строка cpal DeviceId
pub enum VirtualOut { None, CoreAudioUid(String), Device(String) }
pub struct MixParams {
    pub mic_on: bool, pub mic_gain_db: f32,
    pub monitor_volume: f32, pub out_volume: f32,           // положение ползунка 0..=1, кривая внутри (x²)
    pub duck: DuckParams, pub duck_monitor: bool,           // приглушать ли и в своих наушниках
    pub hear_mix: bool,                                     // слышать в наушниках ровно то, что слышат собеседники
    pub stop_fade_ms: f32,
}
pub enum PlayMode { Restart, Overlap, Toggle, Pause, Hold }
pub enum Press { Down, Up }
pub enum Route { Everyone, OnlyMe }                         // OnlyMe: прослушивание
pub struct Voice { pub id: u32, pub path: PathBuf, pub start: u64, pub end: u64,   // кадры
    pub fade_in: u32, pub fade_out: u32, pub gain_db: f32, pub mode: PlayMode,
    pub looped: bool, pub solo: bool /* прервать остальные */, pub route: Route }

impl Engine {
    pub fn start(cfg: EngineConfig) -> Engine;   // не падает: проблемы видны в snapshot().health
    pub fn configure(&self, cfg: EngineConfig);  // пересобирает только то, что изменилось
    pub fn set_mix(&self, mix: MixParams);       // дёшево, можно на каждое движение ползунка
    pub fn trigger(&self, voice: Voice, press: Press);
    pub fn update(&self, voice: Voice);          // поменять громкость/фейды/повтор у играющего
    pub fn seek(&self, id: u32, frame: u64);
    pub fn stop(&self, id: u32);
    pub fn stop_all(&self);
    pub fn probe(&self, on: bool);               // держать микрофон открытым ради индикаторов в настройках
    pub fn calibrate(&self, on: bool);           // измерять громкость голоса; результат в snapshot
    pub fn snapshot(&self) -> Snapshot;          // без блокировок, можно 60 раз в секунду
    pub fn devices() -> Devices;                 // { inputs, outputs: Vec<DeviceInfo{ id, name, is_default }> }
}
pub struct Snapshot { pub mic_db: f32, pub threshold_db: f32, pub speaking: bool, pub duck_db: f32,
    pub monitor_db: f32, pub out_db: f32, pub voices: Vec<Playing>, pub voice_lufs: Option<f32>, pub health: Health }
pub struct Playing { pub id: u32, pub frame: u64, pub paused: bool, pub only_me: bool }
pub struct Health { pub mic: Link, pub monitor: Link, pub virtual_out: Link }
pub enum Link { Off, Starting, Ok, Lost(String), Denied }   // Denied: нет разрешения на микрофон
```

Когда что открыто. Виртуальный выход есть: он и микрофон работают всегда.
Виртуального выхода нет: наушники открыты, пока играет звук, и ещё 30 с. Микрофон
в этом случае открывается, только если включён «Приглушать и в моих наушниках»,
идёт калибровка или `probe(true)`: Bluetooth-гарнитура с открытым микрофоном
переходит в режим разговора и портит звук. В полном простое потоков нет и CPU на нуле.
Наушники при работающем виртуальном выходе закрываются через 30 с тишины.

Пропало устройство: `Lost`, повторные попытки через 0,5, 1, 2, 5 с. Сменилось
устройство по умолчанию: переезжаем на новое сами.

## Контракт `kvak-library`

`model.rs` описывает `Sound`, `Group`, `Settings` (он уже написан, это источник правды).

```rust
pub fn prepare(src: &Path, tmp_dir: &Path, on_progress: &mut dyn FnMut(f32) -> bool) -> Result<Prepared, ImportError>;
    // потоково: декодирование -> 48 кГц -> WAV i16, попутно пики; false из колбэка отменяет
pub struct Prepared { pub wav: PathBuf, pub name: String, pub frames: u64, pub channels: u8, pub peaks: Peaks, pub sound: Range<u64> /* без тишины по краям */ }
pub struct Peaks(Vec<[i8; 2]>)                               // минимум и максимум на столбик, до 1024 столбиков
pub fn measure(wav: &Path, range: Range<u64>) -> io::Result<Loudness>;
pub struct Library { .. }                                    // library.json + sounds/<id>.wav + sounds/<id>.peaks
impl Library { open(dir) / add(Prepared, Sound) / update(Sound) / remove(id) -> Trash / restore(Trash) / groups.. / save() }
```

## Контракт `kvak-platform`

```rust
pub mod virtual_mic {   // единый вид на три ОС
    pub enum State { Ready { target: Target, name: String }, Missing, NeedsRestart, Unsupported(String) }
    pub enum Target { CoreAudioUid(String), DeviceNamed(String) }  // name: что выбирать в Discord
    pub fn detect() -> State;  pub fn install() -> Result<(), Error>;  pub fn uninstall() -> Result<(), Error>;
}
pub mod hotkeys { Combo (строка "Ctrl+Shift+KeyA"), Manager: set(Vec<(Action, Combo)>) -> ошибки по каждой, suspend()/resume(), события Down/Up }
pub mod instance { первый экземпляр слушает сокет; второй передаёт команду и выходит }
pub mod autostart { is_enabled / set }
pub mod paths { data_dir(); переменная KVAK_HOME переопределяет }
```

Виртуальный микрофон везде называется **Kvak Microphone** (на Windows **CABLE Output**).
macOS: драйвер даёт видимое устройство `KvakMicrophone_UID` (только вход) и скрытое
`KvakFeed_UID` (только выход, 48 кГц, стерео, f32); всё записанное в Feed читается из Microphone.
Linux: `module-null-sink sink_name=kvak_feed` и `module-remap-source source_name=kvak_microphone master=kvak_feed.monitor`.

## Оболочка: окна и системы

`crates/app/src/shell/` знает про каждую систему, остальному приложению видно только это:

```rust
/// Крючок winit перед созданием окна. Главное окно и мини-панель различаются по заголовку.
pub fn attributes(attrs: WindowAttributes) -> WindowAttributes;
/// Окно создано и показано впервые: светофор, цвет рамки, уровень, пространства.
pub fn dress_main(window: &winit::window::Window);
pub fn dress_mini(window: &winit::window::Window);
/// Где системе мешать нельзя: отступ слева в верхней строке, логические px (0 вне macOS).
pub fn lead(window: &winit::window::Window) -> f32;
/// Что делает двойной щелчок по шапке (macOS: настройка системы).
pub fn title_double_click(window: &winit::window::Window);
/// Запомнить, где щёлкнули по значку; зовётся первым делом из Tray.clicked.
pub fn tray_clicked() -> Anchor;
/// Левый верхний угол панели размера `size` у якоря, в границах рабочей области экрана.
/// None: система не даёт ставить окна (Wayland).
pub fn place(anchor: &Anchor, size: PhysicalSize<u32>) -> Option<PhysicalPosition<i32>>;
/// Вызывается после Tray::show: на macOS учит значок правой кнопке.
pub fn dress_tray();
/// Есть ли где показать значок (Linux: org.kde.StatusNotifierWatcher).
pub fn has_tray() -> bool;
```

`kvak_platform::virtual_mic::listeners() -> Listeners { count: usize, names: Vec<String> }`:
кто сейчас читает виртуальный микрофон, кроме нас самих.

**Портативная версия.** Если рядом с программой есть папка `kvak-data`, данные лежат в ней.
Порядок: `KVAK_HOME`, `kvak-data` рядом, обычное место.
