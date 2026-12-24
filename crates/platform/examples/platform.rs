//! Что крейт видит на этой машине. Ничего не меняет.

use kvak_platform::{autostart, hotkeys, paths, system, virtual_mic};

fn main() {
    println!("данные:       {}", paths::data_dir().display());
    println!("runtime:      {}", paths::runtime_dir().display());
    println!("микрофон:     {:?}", virtual_mic::detect());
    println!("клавиши:      {:?}", hotkeys::support());
    println!("автозапуск:   {}", autostart::is_enabled());
    println!("языки:        {}", system::languages().join(", "));
    println!("память, байт: {:?}", system::memory_bytes());
}
