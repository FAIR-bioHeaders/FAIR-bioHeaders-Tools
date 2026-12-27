// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The exception classes of `fair_bioheaders_tools._native`. Each is raised
//! by `object::raised`, never by the `new_err` PyO3 gives it.

// `create_exception!` expands to `PyErr::new`.
#![allow(clippy::disallowed_methods)]

use pyo3::create_exception;
use pyo3::exceptions::{PyException, PyValueError};

create_exception!(
    _native,
    EngineErrorBase,
    PyException,
    "A call failure of the engine (never a verdict)."
);
create_exception!(
    _native,
    InternalError,
    EngineErrorBase,
    "A contained internal failure (panic) of the engine."
);
create_exception!(
    _native,
    CancelledError,
    EngineErrorBase,
    "The stream was cancelled."
);
create_exception!(
    _native,
    StateError,
    EngineErrorBase,
    "The stream is finished, in use or poisoned."
);
create_exception!(
    _native,
    MigrateUsageError,
    PyValueError,
    "A migrate usage error (contracts/migrate.md M6.5): `code`, `pointer` and `document`."
);
create_exception!(
    _native,
    ProfileError,
    EngineErrorBase,
    "The requested profile or draft lane is not available."
);
