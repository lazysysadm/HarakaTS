//! Verrouillage `std::sync::Mutex` avec diagnostic uniforme.
//!
//! Remplace l'idiome dispersé `m.lock().unwrap()` : la sémantique est
//! **identique** (panique si le verrou est empoisonné, aucune récupération),
//! mais le message d'empoisonnement est unique et explicite, ce qui facilite
//! le diagnostic quand un thread a paniqué en tenant un verrou partagé.

use std::sync::{Mutex, MutexGuard};

/// Verrouille `m`. Panique (comme `lock().unwrap()`) si le verrou est
/// empoisonné, c'est-à-dire si un thread a paniqué pendant qu'il le tenait.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock()
        .expect("verrou empoisonné : un thread a paniqué sur ce chemin")
}
