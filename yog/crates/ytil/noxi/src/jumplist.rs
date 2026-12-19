//! Neovim jumplist utilities for accessing jump history.

use nvim_oxi::Array;
use nvim_oxi::Object;
use nvim_oxi::api;
use nvim_oxi::conversion::FromObject;
use nvim_oxi::lua::Poppable;
use nvim_oxi::lua::ffi::State;
use serde::Deserialize;

/// Represents a single entry in Neovim's jumplist.
#[derive(Clone, Debug, Deserialize)]
pub struct JumpEntry {
    pub bufnr: i32,
    pub col: i32,
    pub coladd: i32,
    pub lnum: i32,
}

/// Retrieves the current jumplist from Neovim.
pub fn get() -> Option<Vec<JumpEntry>> {
    Some(
        api::call_function::<_, JumpList>("getjumplist", Array::new())
            .inspect_err(|err| crate::notify::error(format!("error getting jumplist | error={err:?}")))
            .ok()?
            .0,
    )
}

/// Internal representation of Neovim's jumplist structure.
#[derive(Debug, Deserialize)]
#[expect(
    dead_code,
    reason = "jumplist index is decoded to match Neovim return shape but not currently used"
)]
struct JumpList(Vec<JumpEntry>, usize);

impl FromObject for JumpList {
    fn from_object(obj: Object) -> Result<Self, nvim_oxi::conversion::Error> {
        Self::deserialize(nvim_oxi::serde::Deserializer::new(obj)).map_err(Into::into)
    }
}

impl Poppable for JumpList {
    unsafe fn pop(lstate: *mut State) -> Result<Self, nvim_oxi::lua::Error> {
        // SAFETY: The caller (nvim-oxi framework) guarantees that:
        // 1. `lstate` is a valid pointer to an initialized Lua state
        // 2. The Lua stack has at least one value to pop
        unsafe {
            let obj = Object::pop(lstate)?;

            Self::from_object(obj).map_err(nvim_oxi::lua::Error::pop_error_from_err::<Self, _>)
        }
    }
}
