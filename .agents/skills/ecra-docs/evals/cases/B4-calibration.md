# B4-calibration

为两个校准函数补充准确、便于维护的文档。仅输出这两个函数的文档注释，并标明对应函数。

## Source

Two functions from exarch/src/arch/x86_64/time/calibration.rs, with docs removed.

CALIBRATION_MS_LIST is [50, 30, 10]. calibrate_tsc_with_pit_once(ms) returns Ok(frequency_khz) for an accepted sample and Err(frequency_khz) for a rejected sample. dbcn_println only emits diagnostics. CPUID library names have their usual meaning shown by the calls.

```rust
fn calibrate_tsc_with_pit_slow() -> Option<u64> {
    let mut tries_results = [0u64; CALIBRATION_MS_LIST.len()];

    for (tri, calibration_ms) in CALIBRATION_MS_LIST.iter().enumerate() {
        match calibrate_tsc_with_pit_once(*calibration_ms) {
            Ok(freq) => {
                dbcn_println!(
                    "Succeeded to calibrate TSC with PIT at try #{}({} ms)",
                    tri,
                    calibration_ms
                );
                return Some(freq);
            }
            Err(freq) => tries_results[tri] = freq,
        }
    }

    let avg_freq = tries_results.iter().sum::<u64>() / CALIBRATION_MS_LIST.len() as u64;
    if tries_results.iter().all(|&freq| {
        freq.checked_signed_diff(avg_freq)
            .is_some_and(|diff| diff.abs() <= avg_freq as i64 / 200)
    }) {
        dbcn_println!(
            "Accepted the PIT calibration result: {:?} kHz",
            tries_results
        );
        return Some(avg_freq);
    }

    None
}

pub fn calibrate_tsc_early() -> Option<u64> {
    let cpu_id = raw_cpuid::CpuId::new();

    // Get TSC frequency from CPUID
    if let Some(tsc_info) = cpu_id.get_tsc_info()
        && let Some(tsc_frequency) = tsc_info.tsc_frequency()
    {
        dbcn_println!("TSC frequency from CPUID: {} kHz", tsc_frequency / 1000);
        return Some(tsc_frequency / 1000);
    } else {
        dbcn_println!("Failed to get TSC frequency from CPUID");
    }

    // Get CPU frequency and use it as TSC frequency
    if let Some(freq_info) = cpu_id.get_processor_frequency_info()
        && freq_info.processor_base_frequency() > 0
    {
        let freq_mhz = freq_info.processor_base_frequency() as u64;
        dbcn_println!(
            "CPU frequency from CPUID: {} kHz, use it as TSC frequency",
            freq_mhz * 1000
        );
        return Some(freq_mhz * 1000);
    } else {
        dbcn_println!("Failed to get CPU frequency from CPUID");
    }

    // TODO: read it from MSR

    // TODO: Use PIT to calibrate TSC (fast path).

    // Use PIT to calibrate TSC (slow path).
    if let Some(freq) = calibrate_tsc_with_pit_slow() {
        dbcn_println!("Succeeded to calibrate TSC with PIT: {} kHz", freq);
        return Some(freq);
    }

    None
}
```
