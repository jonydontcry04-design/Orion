//! How much of the card's memory the processor reaches at once (Resizable
//! BAR), read from the memory ranges Windows gave the device. Read only.
use crate::pcsetup::{Check, Status};
use windows::{
    Win32::Devices::DeviceAndDriverInstallation::*,
    core::{PCWSTR, w},
};

/// The display class (`GUID_DEVCLASS_DISPLAY`), as the device list filters it.
const DISPLAY_CLASS: PCWSTR = w!("{4d36e968-e325-11ce-bfc1-08002be10318}");
/// Below this a card is an integrated one or too small for the game.
const DISCRETE_BYTES: u64 = 4 << 30;

/// The part of a PCI device's instance ID that names the model of the card.
pub(super) fn pci_id(vendor: u32, device: u32, subsystem: u32, revision: u32) -> String {
    format!("PCI\\VEN_{vendor:04X}&DEV_{device:04X}&SUBSYS_{subsystem:08X}&REV_{revision:02X}\\")
}

/// `None` where the range could not be read, or for a card it says nothing
/// about: an unknown layout never warns.
///
/// `card` is the family (`crate::hardware::architecture`). The steps to turn
/// it on go only to a card that has it, on a PC that starts through UEFI:
/// with the older start, these settings can keep Windows from starting.
pub(super) fn check(aperture: Option<u64>, vram: u64, card: &str, uefi: bool) -> Option<Check> {
    let aperture = aperture?;
    if vram < DISCRETE_BYTES {
        return None;
    }
    let title = "Resizable BAR";
    // Advice, not a fault: what it brings depends on the PC.
    let capable = matches!(card, "ampere" | "ada" | "blackwell" | "rdna2" | "rdna3" | "rdna4" | "arc");
    Some(if aperture < vram && !uefi {
        Check::new("pcie", title, Status::Info, "Off. Windows starts in legacy BIOS mode here, and Resizable BAR needs UEFI. Do not turn it on: Windows might not start.")
    } else if aperture < vram {
        let off = Check::new("pcie", title, Status::Info, "Off. The processor reaches the card's memory through a small window. If your motherboard and card support it, turn on Resizable BAR and Above 4G Decoding in the BIOS. The gain depends on the PC.");
        if capable { off.guide("bar-bios") } else { off }
    } else {
        Check::new("pcie", title, Status::Ok, "On. The processor reaches all of the card's memory.")
    })
}

/// Whether this Windows started through UEFI. Unknown counts as not.
pub(super) fn uefi() -> bool {
    use windows::Win32::System::SystemInformation::{FIRMWARE_TYPE, FirmwareTypeUefi, GetFirmwareType};
    let mut kind = FIRMWARE_TYPE::default();
    // SAFETY: a live output of its type.
    unsafe { GetFirmwareType(&mut kind) }.is_ok() && kind == FirmwareTypeUefi
}

/// The largest memory range of the present card `id` names ([`pci_id`]). Of
/// two equal cards the smaller answer, so one restricted card is not hidden.
pub(super) fn aperture(id: &str) -> Option<u64> {
    instances()
        .iter()
        .filter(|name| name.to_ascii_uppercase().starts_with(id))
        .filter_map(|name| largest_range(name))
        .min()
}

fn instances() -> Vec<String> {
    let flags = CM_GETIDLIST_FILTER_CLASS | CM_GETIDLIST_FILTER_PRESENT;
    let mut len = 0;
    // SAFETY: a live count and a static, terminated filter.
    if unsafe { CM_Get_Device_ID_List_SizeW(&mut len, DISPLAY_CLASS, flags) } != CR_SUCCESS {
        return Vec::new();
    }
    let mut names = vec![0u16; len as usize];
    // SAFETY: the buffer's own length goes with it.
    if unsafe { CM_Get_Device_ID_ListW(DISPLAY_CLASS, &mut names, flags) } != CR_SUCCESS {
        return Vec::new();
    }
    names.split(|c| *c == 0).filter(|name| !name.is_empty()).map(String::from_utf16_lossy).collect()
}

fn largest_range(instance: &str) -> Option<u64> {
    let name: Vec<u16> = instance.encode_utf16().chain([0]).collect();
    let (mut device, mut config) = (0, 0);
    // SAFETY: a terminated name and live outputs. Each handle is freed once.
    unsafe {
        if CM_Locate_DevNodeW(&mut device, PCWSTR(name.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS
            || CM_Get_First_Log_Conf(Some(&mut config), device, ALLOC_LOG_CONF) != CR_SUCCESS
        {
            return None;
        }
        let (mut at, mut largest) = (config, None);
        loop {
            let (mut next, mut kind) = (0, ResType_All);
            let found = CM_Get_Next_Res_Des(&mut next, at, ResType_All, Some(&mut kind), 0) == CR_SUCCESS;
            if at != config {
                let _ = CM_Free_Res_Des_Handle(at);
            }
            if !found {
                break;
            }
            at = next;
            if kind == ResType_Mem || kind == ResType_MemLarge {
                largest = largest.max(range(next));
            }
        }
        let _ = CM_Free_Log_Conf_Handle(config);
        largest
    }
}

/// # Safety
/// `descriptor` is a live handle of a memory range.
unsafe fn range(descriptor: usize) -> Option<u64> {
    let mut len = 0;
    // SAFETY: the caller's handle and a live count.
    if unsafe { CM_Get_Res_Des_Data_Size(&mut len, descriptor, 0) } != CR_SUCCESS {
        return None;
    }
    let mut data = vec![0u8; len as usize];
    // SAFETY: the buffer's own length goes with it.
    (unsafe { CM_Get_Res_Des_Data(descriptor, data.as_mut_ptr().cast(), len, 0) } == CR_SUCCESS)
        .then(|| allocated(&data))?
}

/// The size in an allocated range's `MEM_DES` or `MEM_LARGE_DES`: two 32-bit
/// fields, then the first and the last address.
fn allocated(data: &[u8]) -> Option<u64> {
    let word = |at: usize| Some(u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?));
    word(16)?.checked_sub(word(8)?)?.checked_add(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_smaller_than_the_card_is_advice_and_never_a_fault() {
        let (small, whole) = (256 << 20, 8 << 30);
        // The driver keeps a part: an 8 GB card reports a little less.
        let vram = whole - (40 << 20);
        let off = check(Some(small), vram, "rdna3", true).unwrap();
        assert_eq!((off.id, off.status), ("pcie", Status::Info));
        assert!(off.fix.is_none() && off.detail.starts_with("Off."));
        assert_eq!(off.guide, Some("bar-bios"));
        // No steps for a card without it, nor where they could stop Windows.
        assert_eq!(check(Some(small), vram, "turing", true).unwrap().guide, None);
        let legacy = check(Some(small), vram, "rdna3", false).unwrap();
        assert!(legacy.guide.is_none() && legacy.detail.contains("legacy"));
        assert_eq!(check(Some(whole), vram, "rdna3", true).unwrap().status, Status::Ok);
        assert_eq!(check(Some(whole), vram, "rdna3", true).unwrap().guide, None);
        // Half of the card is still a window.
        assert_eq!(check(Some(whole / 2), vram, "rdna3", true).unwrap().status, Status::Info);
        assert!(check(None, vram, "rdna3", true).is_none(), "unknown never warns");
        assert!(check(Some(small), 512 << 20, "rdna3", true).is_none(), "integrated");
    }

    #[test]
    fn the_range_is_read_from_the_descriptor_and_a_short_one_is_refused() {
        let mut data = vec![0u8; 8];
        data.extend(0xD000_0000u64.to_le_bytes());
        assert_eq!(allocated(&data), None);
        data.extend(0xDFFF_FFFFu64.to_le_bytes());
        assert_eq!(allocated(&data), Some(256 << 20));
        data[16..24].fill(0);
        assert_eq!(allocated(&data), None, "ends before it starts");
    }

    #[test]
    fn the_card_is_named_as_windows_names_it() {
        assert_eq!(pci_id(0x1002, 0x7480, 0x242B_1458, 0xCF), "PCI\\VEN_1002&DEV_7480&SUBSYS_242B1458&REV_CF\\");
        assert_eq!(aperture("PCI\\VEN_0000&DEV_0000&SUBSYS_00000000&REV_00\\"), None);
    }
    #[test]
    #[ignore = "reads this PC's own card"]
    fn this_pc() {
        for card in super::super::hardware::adapters() {
            let bytes = card.pci.as_deref().and_then(aperture);
            println!("{}: {:?} MiB of {} MiB", card.gpu, bytes.map(|b| b >> 20), card.vram >> 20);
        }
    }
}
