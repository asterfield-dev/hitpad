//! Звуковое ядро kvak. Без зависимостей и без обращений к ОС.
//!
//! Всё, что вызывается из аудиопотока, не выделяет память, не блокируется
//! и не паникует. Частота внутри приложения одна: [`RATE`].

pub mod biquad;
pub mod bridge;
pub mod ducker;
pub mod limiter;
pub mod link;
pub mod loudness;
pub mod resample;
pub mod ring;
pub mod smooth;

/// Внутренняя частота дискретизации, Гц.
pub const RATE: u32 = 48_000;

/// Самый тихий уровень, который ещё показываем и считаем, дБ.
pub const FLOOR_DB: f32 = -100.0;

#[inline]
pub fn db_to_gain(db: f32) -> f32 {
    (db * (std::f32::consts::LN_10 / 20.0)).exp()
}

#[inline]
pub fn gain_to_db(gain: f32) -> f32 {
    if gain <= 1e-5 { FLOOR_DB } else { 20.0 * gain.log10() }
}

/// Уровень в дБ по среднему квадрату.
#[inline]
pub fn power_to_db(power: f32) -> f32 {
    if power <= 1e-10 { FLOOR_DB } else { 10.0 * power.log10() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_round_trip() {
        for db in [-60.0f32, -12.0, -1.0, 0.0, 6.0] {
            assert!((gain_to_db(db_to_gain(db)) - db).abs() < 1e-3);
        }
        assert_eq!(gain_to_db(0.0), FLOOR_DB);
        assert_eq!(power_to_db(0.0), FLOOR_DB);
    }
}
