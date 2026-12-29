//! What the PC is doing right now, for the gauges on Home. Windows' own
//! counters, the ones Task Manager reads, so they work with every card.
//! Nothing is estimated: a counter that does not answer is `None`.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Live {
    /// Of all processors, in percent.
    pub cpu: Option<f32>,
    pub ram_used: Option<u64>,
    pub ram_total: Option<u64>,
    /// The busiest engine of the main card, in percent.
    pub gpu: Option<f32>,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
}

#[tauri::command(async)]
pub(crate) fn live_usage() -> Live {
    #[cfg(windows)]
    {
        windows_usage::read()
    }
    #[cfg(not(windows))]
    {
        Live::default()
    }
}

/// The part of a counter's instance that names the card, as `luid_0x..._0x...`.
#[cfg(any(windows, test))]
fn card_tag(high: i32, low: u32) -> String {
    format!("luid_0x{:08x}_0x{low:08x}", high as u32)
}

/// Every process has its own row for an engine. Task Manager's figure is the
/// sum of an engine's rows, and the card is as busy as its busiest engine.
#[cfg(any(windows, test))]
fn busiest_engine(rows: &[(String, f64)], card: &str) -> Option<f32> {
    let mut engines = std::collections::HashMap::<&str, f64>::new();
    for (name, value) in rows {
        if value.is_finite() && let Some(at) = name.find(card) {
            *engines.entry(&name[at..]).or_default() += value.max(0.0);
        }
    }
    engines.into_values().reduce(f64::max).map(|busy| busy.clamp(0.0, 100.0) as f32)
}

#[cfg(windows)]
mod windows_usage {
    use super::{Live, busiest_engine, card_tag};
    use std::sync::Mutex;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
    use windows::Win32::System::Performance::{
        PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW,
        PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    };
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows::core::{PCWSTR, w};

    struct Sampler {
        query: PDH_HQUERY,
        cpu: Option<PDH_HCOUNTER>,
        engines: Option<PDH_HCOUNTER>,
        memory: Option<PDH_HCOUNTER>,
        card: Option<(String, u64)>,
    }

    // SAFETY: PDH handles may be used from any thread; the mutex allows one at a time.
    unsafe impl Send for Sampler {}

    impl Drop for Sampler {
        fn drop(&mut self) {
            // SAFETY: the query this opened.
            unsafe { PdhCloseQuery(self.query) };
        }
    }

    static SAMPLER: Mutex<Option<Sampler>> = Mutex::new(None);

    /// The card with the most memory of its own.
    fn main_card() -> Option<(String, u64)> {
        // SAFETY: DXGI owns the adapters and fills their descriptors.
        unsafe {
            let factory = CreateDXGIFactory1::<IDXGIFactory1>().ok()?;
            (0..)
                .map_while(|index| factory.EnumAdapters1(index).ok())
                .filter_map(|adapter| adapter.GetDesc1().ok())
                .filter(|desc| desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
                .max_by_key(|desc| desc.DedicatedVideoMemory)
                .map(|desc| (card_tag(desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart), desc.DedicatedVideoMemory as u64))
        }
    }

    impl Sampler {
        fn open() -> Option<Self> {
            let mut query = PDH_HQUERY::default();
            // SAFETY: out handles and constant, terminated paths.
            unsafe {
                if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                    return None;
                }
                let add = |path: PCWSTR| {
                    let mut counter = PDH_HCOUNTER::default();
                    (PdhAddEnglishCounterW(query, path, 0, &mut counter) == 0).then_some(counter)
                };
                let sampler = Self {
                    query,
                    cpu: add(w!(r"\Processor Information(_Total)\% Processor Time")),
                    engines: add(w!(r"\GPU Engine(*)\Utilization Percentage")),
                    memory: add(w!(r"\GPU Adapter Memory(*)\Dedicated Usage")),
                    card: main_card(),
                };
                // Rates need a first sample to count from.
                PdhCollectQueryData(query);
                Some(sampler)
            }
        }
    }

    fn rows(counter: Option<PDH_HCOUNTER>) -> Vec<(String, f64)> {
        let Some(counter) = counter else { return Vec::new() };
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: the first call only asks for the size. The buffer is aligned for
        // the items, as long as PDH asked for, and outlives the names it holds.
        unsafe {
            if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None) != PDH_MORE_DATA {
                return Vec::new();
            }
            let item = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            let mut buffer = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); (size as usize).div_ceil(item)];
            if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, Some(buffer.as_mut_ptr())) != 0 {
                return Vec::new();
            }
            buffer
                .iter()
                .take(count as usize)
                .filter(|row| row.FmtValue.CStatus <= 1)
                .filter_map(|row| Some((row.szName.to_string().ok()?.to_lowercase(), row.FmtValue.Anonymous.doubleValue)))
                .collect()
        }
    }

    pub(super) fn read() -> Live {
        let mut live = Live::default();
        let mut memory = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: a sized structure to fill.
        if unsafe { GlobalMemoryStatusEx(&mut memory) }.is_ok() {
            live.ram_total = Some(memory.ullTotalPhys);
            live.ram_used = Some(memory.ullTotalPhys.saturating_sub(memory.ullAvailPhys));
        }
        let mut sampler = SAMPLER.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if sampler.is_none() {
            *sampler = Sampler::open();
            live.vram_total = sampler.as_ref().and_then(|s| s.card.as_ref()).map(|card| card.1);
            return live;
        }
        let Some(sampler) = sampler.as_ref() else { return live };
        // SAFETY: the query this holds open.
        if unsafe { PdhCollectQueryData(sampler.query) } != 0 {
            return live;
        }
        live.cpu = rows(sampler.cpu).first().map(|row| row.1.clamp(0.0, 100.0) as f32);
        if let Some((card, total)) = &sampler.card {
            live.vram_total = Some(*total);
            live.gpu = busiest_engine(&rows(sampler.engines), card);
            live.vram_used = rows(sampler.memory).iter().find(|row| row.0.contains(card)).map(|row| row.1.max(0.0) as u64);
        }
        live
    }

    #[test]
    fn the_real_counters_answer_with_believable_figures() {
        let first = read();
        assert!(first.ram_total.unwrap() >= first.ram_used.unwrap());
        std::thread::sleep(std::time::Duration::from_millis(400));
        let live = read();
        assert!(live.cpu.is_none_or(|v| (0.0..=100.0).contains(&v)));
        assert!(live.gpu.is_none_or(|v| (0.0..=100.0).contains(&v)));
        if let (Some(used), Some(total)) = (live.vram_used, live.vram_total) {
            assert!(used <= total + total / 8, "{used} of {total}");
        }
        println!("{live:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_is_as_busy_as_the_sum_on_its_busiest_engine() {
        let card = card_tag(0, 0xd1a5);
        assert_eq!(card, "luid_0x00000000_0x0000d1a5");
        let row = |pid, luid: &str, engine, value| (format!("pid_{pid}_{luid}_phys_0_eng_{engine}"), value);
        let rows = [
            row(4, &card, "0_engtype_3d", 30.0),
            row(9, &card, "0_engtype_3d", 25.0),
            row(9, &card, "1_engtype_copy", 40.0),
            row(9, "luid_0x00000000_0x00000001", "0_engtype_3d", 99.0),
        ];
        assert_eq!(busiest_engine(&rows, &card), Some(55.0));
        assert_eq!(busiest_engine(&rows, "luid_0x00000001_0x00000000"), None);
        assert_eq!(busiest_engine(&[row(1, &card, "0", 80.0), row(2, &card, "0", 70.0)], &card), Some(100.0));
    }
}
