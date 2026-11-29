//! Tests only: the D3D12 Agility SDK opt-in, as `apps/victory/src/main.rs`
//! has it, so that the card tests get Shader Model 6.6 on Windows 10 (its
//! inbox runtime stops at 6.5 and they skip). The runtime is looked for in a
//! `D3D12` folder beside the test executable; without it nothing changes.

#[repr(transparent)]
pub struct SdkPath(*const u8);
// SAFETY: a pointer to a constant C string.
unsafe impl Sync for SdkPath {}

#[used]
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static D3D12SDKVersion: u32 = 614;

#[used]
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static D3D12SDKPath: SdkPath = SdkPath(c".\\D3D12\\".as_ptr().cast());
