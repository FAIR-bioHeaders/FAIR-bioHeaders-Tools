// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Python objects and exceptions, every one created fallibly: an allocation
//! that fails is Python's own `MemoryError`.
//!
//! PyO3's constructors (`PyDict::new`, `PyString::new`, `into_pyobject` of a
//! number or a string) panic instead, which reaches Python as a
//! `PanicException`. Its `X::new_err(message)` is worse: the message object
//! is created after PyO3 has left the code that contains panics, so one that
//! cannot be allocated aborts the process. `clippy.toml` refuses both in
//! this crate.
//!
//! What this cannot cover is PyO3's own code: reading the arguments of a
//! call, and the exception for one of the wrong type.

use pyo3::exceptions::PyMemoryError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyString, PyTuple};
use pyo3::{PyTypeInfo, ffi};
use std::convert::Infallible;
use std::ffi::{CStr, CString, OsStr};

/// A Python object from a new reference, or the error Python set.
///
/// # Safety
/// `ptr` is a new reference, or NULL with a Python error set.
unsafe fn owned<'py>(py: Python<'py>, ptr: *mut ffi::PyObject) -> PyResult<Bound<'py, PyAny>> {
    // SAFETY: as this function's.
    unsafe { Bound::from_owned_ptr_or_err(py, ptr) }
}

/// A length as Python counts it.
fn size(len: usize) -> PyResult<ffi::Py_ssize_t> {
    ffi::Py_ssize_t::try_from(len).map_err(|_| raised::<PyMemoryError>("too large for an object"))
}

/// A value this binding hands to Python.
pub(crate) trait ToPy<'py> {
    fn to_py(self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>>;
}

impl<'py, T> ToPy<'py> for Bound<'py, T> {
    fn to_py(self, _: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        Ok(self.into_any())
    }
}

impl<'py, T> ToPy<'py> for &Bound<'py, T> {
    fn to_py(self, _: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        Ok(self.clone().into_any())
    }
}

impl<'py> ToPy<'py> for Py<PyAny> {
    fn to_py(self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        Ok(self.into_bound(py))
    }
}

impl<'py> ToPy<'py> for &str {
    fn to_py(self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        Ok(text(py, self)?.into_any())
    }
}

impl<'py> ToPy<'py> for &String {
    fn to_py(self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.as_str().to_py(py)
    }
}

impl<'py> ToPy<'py> for String {
    fn to_py(self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.as_str().to_py(py)
    }
}

/// A path as `os.fsdecode` gives it.
impl<'py> ToPy<'py> for &OsStr {
    fn to_py(self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        if let Some(utf8) = self.to_str() {
            return utf8.to_py(py);
        }
        #[cfg(unix)]
        {
            let bytes = std::os::unix::ffi::OsStrExt::as_bytes(self);
            let len = size(bytes.len())?;
            // SAFETY: `bytes` is valid for `len` bytes, which are copied; a
            // new reference, or NULL with an error set.
            unsafe {
                owned(
                    py,
                    ffi::PyUnicode_DecodeFSDefaultAndSize(bytes.as_ptr().cast(), len),
                )
            }
        }
        #[cfg(windows)]
        {
            let wide: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(self).collect();
            let len = size(wide.len())?;
            // SAFETY: `wide` is valid for `len` units, which are copied; a
            // new reference, or NULL with an error set.
            unsafe { owned(py, ffi::PyUnicode_FromWideChar(wide.as_ptr(), len)) }
        }
        #[cfg(not(any(unix, windows)))]
        self.to_string_lossy().to_py(py)
    }
}

/// `True` or `False`: they exist already.
impl<'py> ToPy<'py> for bool {
    fn to_py(self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        Ok(pyo3::types::PyBool::new(py, self).to_owned().into_any())
    }
}

impl<'py> ToPy<'py> for i64 {
    fn to_py(self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        // SAFETY: a new reference, or NULL with an error set.
        unsafe { owned(py, ffi::PyLong_FromLongLong(self)) }
    }
}

impl<'py> ToPy<'py> for u64 {
    fn to_py(self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        // SAFETY: a new reference, or NULL with an error set.
        unsafe { owned(py, ffi::PyLong_FromUnsignedLongLong(self)) }
    }
}

macro_rules! integers {
    ($($small:ty => $wide:ty),*) => {$(
        impl<'py> ToPy<'py> for $small {
            fn to_py(self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
                (self as $wide).to_py(py)
            }
        }
    )*};
}
// Each fits the wider type (`usize` has at most 64 bits).
integers!(u8 => u64, u32 => u64, usize => u64, i32 => i64);

impl<'py> ToPy<'py> for f64 {
    fn to_py(self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        // SAFETY: a new reference, or NULL with an error set.
        unsafe { owned(py, ffi::PyFloat_FromDouble(self)) }
    }
}

impl<'py, T: ToPy<'py>> ToPy<'py> for Option<T> {
    fn to_py(self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        match self {
            Some(value) => value.to_py(py),
            None => Ok(py.None().into_bound(py)),
        }
    }
}

/// A `list`; each item is dropped once converted.
impl<'py, T: ToPy<'py>> ToPy<'py> for Vec<T> {
    fn to_py(self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        list(py, self)
    }
}

impl<'py, A: ToPy<'py>, B: ToPy<'py>> ToPy<'py> for (A, B) {
    fn to_py(self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        Ok(tuple(py, [self.0.to_py(py)?, self.1.to_py(py)?])?.into_any())
    }
}

impl<'py, A: ToPy<'py>, B: ToPy<'py>, C: ToPy<'py>> ToPy<'py> for (A, B, C) {
    fn to_py(self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let items = [self.0.to_py(py)?, self.1.to_py(py)?, self.2.to_py(py)?];
        Ok(tuple(py, items)?.into_any())
    }
}

/// A `str`.
pub(crate) fn text<'py>(py: Python<'py>, text: &str) -> PyResult<Bound<'py, PyString>> {
    PyString::from_bytes(py, text.as_bytes())
}

/// A `bytes` copy of `data`.
pub(crate) fn bytes<'py>(py: Python<'py>, data: &[u8]) -> PyResult<Bound<'py, PyAny>> {
    let len = size(data.len())?;
    // SAFETY: `data` is valid for `len` bytes, which are copied; a new
    // reference, or NULL with an error set.
    unsafe {
        owned(
            py,
            ffi::PyBytes_FromStringAndSize(data.as_ptr().cast(), len),
        )
    }
}

/// An `int` of any size from its base 16 text (`-ff`). A base that is a
/// power of two has no digit limit (`sys.set_int_max_str_digits`) and takes
/// time linear in the length.
pub(crate) fn int_base16<'py>(py: Python<'py>, digits: String) -> PyResult<Bound<'py, PyAny>> {
    let digits = CString::new(digits)
        .map_err(|_| raised::<crate::InternalError>("internal error: a NUL in a number"))?;
    // SAFETY: `digits` ends in a NUL; a new reference, or NULL with an error
    // set.
    unsafe {
        owned(
            py,
            ffi::PyLong_FromString(digits.as_ptr(), std::ptr::null_mut(), 16),
        )
    }
}

/// A `tuple` of `items`.
pub(crate) fn tuple<'py, T: ToPy<'py>>(
    py: Python<'py>,
    items: impl IntoIterator<Item = T, IntoIter: ExactSizeIterator>,
) -> PyResult<Bound<'py, PyTuple>> {
    let items = items.into_iter();
    let len = size(items.len())?;
    // SAFETY: a new reference, or NULL with an error set.
    let out = unsafe { owned(py, ffi::PyTuple_New(len)) }?;
    for (i, item) in (0..len).zip(items) {
        let item = item.to_py(py)?;
        // SAFETY: `out` is a tuple of `len` slots that nothing else holds
        // yet, and `i < len`; the reference is stolen, also on failure.
        if unsafe { ffi::PyTuple_SetItem(out.as_ptr(), i, item.into_ptr()) } != 0 {
            return Err(PyErr::fetch(py));
        }
    }
    Ok(out.cast_into()?)
}

/// A `list` of `items`, each converted (and dropped) in turn.
fn list<'py, T: ToPy<'py>>(py: Python<'py>, items: Vec<T>) -> PyResult<Bound<'py, PyAny>> {
    let len = size(items.len())?;
    // SAFETY: a new reference, or NULL with an error set.
    let out = unsafe { owned(py, ffi::PyList_New(len)) }?;
    for (i, item) in (0..len).zip(items) {
        let item = item.to_py(py)?;
        // SAFETY: `out` is a list of `len` slots and `i < len`; the
        // reference is stolen, also on failure.
        if unsafe { ffi::PyList_SetItem(out.as_ptr(), i, item.into_ptr()) } != 0 {
            return Err(PyErr::fetch(py));
        }
    }
    Ok(out)
}

/// A `dict` being filled, or returned to Python.
pub(crate) struct Dict<'py>(Bound<'py, PyDict>);

impl<'py> Dict<'py> {
    pub(crate) fn new(py: Python<'py>) -> PyResult<Dict<'py>> {
        // SAFETY: a new reference, or NULL with an error set.
        Ok(Dict(unsafe { owned(py, ffi::PyDict_New()) }?.cast_into()?))
    }

    /// `value`, which must be a `dict`.
    pub(crate) fn of(value: Bound<'py, PyAny>) -> PyResult<Dict<'py>> {
        Ok(Dict(value.cast_into()?))
    }

    pub(crate) fn set_item(&self, key: impl ToPy<'py>, value: impl ToPy<'py>) -> PyResult<()> {
        let py = self.0.py();
        self.0.set_item(key.to_py(py)?, value.to_py(py)?)
    }

    /// The `dict` under `key`.
    pub(crate) fn dict(&self, key: &str) -> PyResult<Dict<'py>> {
        let key = text(self.0.py(), key)?;
        Dict::of(self.0.as_any().get_item(key)?)
    }
}

impl<'py> ToPy<'py> for Dict<'py> {
    fn to_py(self, _: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        Ok(self.0.into_any())
    }
}

/// So that a `#[pymethods]` function can return one.
impl<'py> IntoPyObject<'py> for Dict<'py> {
    type Target = PyDict;
    type Output = Bound<'py, PyDict>;
    type Error = Infallible;

    fn into_pyobject(self, _: Python<'py>) -> Result<Self::Output, Self::Error> {
        Ok(self.0)
    }
}

/// A `list` being filled.
pub(crate) struct List<'py>(Bound<'py, PyList>);

impl<'py> List<'py> {
    pub(crate) fn new(py: Python<'py>) -> PyResult<List<'py>> {
        // SAFETY: a new reference, or NULL with an error set.
        Ok(List(unsafe { owned(py, ffi::PyList_New(0)) }?.cast_into()?))
    }

    pub(crate) fn append(&self, value: impl ToPy<'py>) -> PyResult<()> {
        self.0.append(value.to_py(self.0.py())?)
    }
}

impl<'py> ToPy<'py> for List<'py> {
    fn to_py(self, _: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        Ok(self.0.into_any())
    }
}

/// `module.name`, imported when it is not yet.
pub(crate) fn imported<'py>(
    py: Python<'py>,
    module: &CStr,
    name: &str,
) -> PyResult<Bound<'py, PyAny>> {
    // SAFETY: `module` ends in a NUL; a new reference, or NULL with an error
    // set.
    let module = unsafe { owned(py, ffi::PyImport_ImportModule(module.as_ptr())) }?;
    module.getattr(text(py, name)?)
}

/// `object.name = value`.
pub(crate) fn set_attr<'py>(
    object: &Bound<'py, PyAny>,
    name: &str,
    value: impl ToPy<'py>,
) -> PyResult<()> {
    let py = object.py();
    object.setattr(text(py, name)?, value.to_py(py)?)
}

/// An exception `T(*args)`; `Err` is why there is none (`MemoryError`).
pub(crate) fn exception<'py, T: PyTypeInfo>(
    py: Python<'py>,
    args: impl IntoIterator<Item = Bound<'py, PyAny>, IntoIter: ExactSizeIterator>,
) -> PyResult<Bound<'py, PyAny>> {
    T::type_object(py).call1(tuple(py, args)?)
}

/// The error that raises `exception`, or says why there is none.
pub(crate) fn error(exception: PyResult<Bound<'_, PyAny>>) -> PyErr {
    exception.map_or_else(|e| e, PyErr::from_value)
}

/// The error `T(message)`, or a plain `MemoryError` when memory runs out
/// creating it.
pub(crate) fn raised<T: PyTypeInfo>(message: impl AsRef<str>) -> PyErr {
    Python::attach(|py| {
        error(
            message
                .as_ref()
                .to_py(py)
                .and_then(|m| exception::<T>(py, [m])),
        )
    })
}
