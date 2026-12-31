//! Source rewrites and conservative skips for item-qualification.

pub mod associated_constructor {
    use std::path::PathBuf;
    fn run() {
        let _ = PathBuf::new();
    }
}

pub mod avoid_duplicate_import {
    use std::path::PathBuf;
    fn run(_: PathBuf) -> PathBuf {
        PathBuf::new()
    }
}

pub mod conditional_import {
    #[cfg(unix)]
    use a::Thing;

    use crate::a;
    use crate::b;
    fn run(_: b::Other) {}
}

pub mod crate_type {
    struct Data;
    fn run(_: crate::Data) {}
}

pub mod function_call {
    use std::mem;
    fn run() {
        mem::drop(1);
    }
}

pub mod function_values {
    use std::path::PathBuf;
    fn run(text: &str) {
        let _ = text.trim_matches(char::is_whitespace);
        let _ = Some(text).map(str::trim);
        let _ = [1].into_iter().for_each(std::mem::drop);
        let _ = std::mem::size_of::<PathBuf>;
    }
}

pub mod generic_clash {
    fn run<PathBuf>(_: std::path::PathBuf) {}
}

pub mod import_constant {
    use std::u32::MAX;
    fn run() -> u32 {
        MAX
    }
}

pub mod import_enum_receiver {
    use std::sync::atomic::Ordering;
    fn run() {
        let _ = Ordering::Relaxed;
    }
}

pub mod import_type {
    use std::path::PathBuf;
    fn run(_: PathBuf) {}
}

pub mod macro_generated_import {
    m!();
    fn run(_: std::path::PathBuf) {}
}

pub mod macro_tokens {
    fn run() {
        m!(std::path::PathBuf);
    }
}

pub mod preserve_generics {
    use std::collections::HashMap;
    fn run() -> HashMap<String, u8> {
        HashMap::<String, u8>::new()
    }
}

pub mod protected_names {
    fn custom(
        _: external::Error,
        _: external::String,
        _: external::Result<()>,
        _: external::Option<()>,
        _: external::Vec<u8>,
        _: external::Box<u8>,
    ) -> String {
        String::new()
    }

    fn constructors() {
        let _ = external::String::new();
        let _ = external::Error::new();
    }

    fn traits(_: impl external::Clone + external::Future<Output = ()>) {}
}

pub mod qualified_block_glob {
    fn run(_: std::path::PathBuf) {
        use local::*;
    }
}

pub mod qualified_clash {
    struct PathBuf;
    fn run(_: std::path::PathBuf) {}
}

pub mod qualified_result_aliases {
    fn run() -> std::io::Result<std::fmt::Result> {
        Ok(Ok(()))
    }

    fn core_format() -> core::fmt::Result {
        Ok(())
    }

    fn custom(_: anyhow::Result<()>, _: rootcause::Result<()>) {}
}

pub mod same_module_const_clash {
    const VALUE: u8 = 1;
    fn run<const VALUE: u8>() -> u8 {
        crate::VALUE
    }
}

pub mod same_module_generic_clash {
    struct Data;
    fn run<Data>(_: crate::Data) {}
}

pub mod same_name_imports {
    use a::Thing;

    use crate::a;
    use crate::b;
    fn run(_: Thing, _: b::Thing) {}
}

pub mod self_generic_shadow {
    pub struct Data;

    pub fn run<Data>(_: self::Data, _: Data) {}
}

pub mod self_type {
    struct Data;
    fn run(_: Data) {}
}

pub mod standard_import_conflict {
    use std::time::Duration;
    fn run(_: external::Duration) -> Duration {
        Duration::ZERO
    }
}

pub mod standard_names {
    fn run(_: std::string::String, _: alloc::vec::Vec<u8>, _: core::option::Option<()>, _: std::io::Error) {}
}

pub mod standard_result {
    fn run(_: std::result::Result<(), ()>) {}
}

pub mod unqualified_enum {
    enum Kind {
        Value,
    }
    fn run() -> Kind {
        Kind::Value
    }
}

pub mod source_visible_macros {
    fn run(_: std::path::PathBuf) {
        arbitrary_macro!();
    }

    #[fixture::custom_attribute]
    fn attributed(_: std::time::Instant) {}
}

pub mod conditional_name_collision {
    #[cfg(unix)]
    use other::PathBuf;

    fn run(_: std::path::PathBuf, _: std::time::Instant) {}
}

pub mod conditional_source_binding {
    #[cfg(unix)]
    use std as platform;

    fn run(_: platform::path::PathBuf) {}
}

pub mod conditional_wildcard {
    #[cfg(unix)]
    use other::*;

    fn run(_: std::path::PathBuf) {}
}

pub mod primitive_associated_constants {
    fn limits() {
        let _ = i8::MAX;
        let _ = i16::MAX;
        let _ = i32::MAX;
        let _ = i64::MAX;
        let _ = i128::MAX;
        let _ = isize::MAX;
        let _ = u8::MAX;
        let _ = u16::MAX;
        let _ = u32::MAX;
        let _ = u64::MAX;
        let _ = u128::MAX;
        let _ = usize::MAX;
        let _ = f16::INFINITY;
        let _ = f32::INFINITY;
        let _ = f64::INFINITY;
        let _ = f128::INFINITY;
        let _ = char::MAX;
        let _ = std::primitive::i64::MAX;
        let _ = core::primitive::f64::INFINITY;
    }

    fn convert(value: usize) -> i64 {
        i64::try_from(value).unwrap_or(i64::MAX)
    }
}

pub mod conditional_paths {
    #[cfg(test)]
    fn test_only(error: &std::io::Error) {
        let _ = error.kind() == std::io::ErrorKind::NotFound;
    }

    #[cfg_attr(feature = "optional", cfg(unix))]
    fn configured(_: std::time::Instant) {}

    fn conditional_statement() {
        #[cfg(unix)]
        let _ = std::path::PathBuf::new();
    }

    fn conditional_arm() {
        match () {
            #[cfg(unix)]
            () => {
                let _ = std::net::Ipv4Addr::LOCALHOST;
            }
            _ => {}
        }
    }
}

pub mod conditional_reuse {
    #[cfg(all())]
    fn test_only(_: std::time::Duration) {}

    fn always(_: std::time::Duration) {}
}

pub mod conditional_module {
    #[cfg(all())]
    mod tests {
        fn run(_: std::path::PathBuf) {}
    }
}

pub mod qualified_trait_imports {
    struct Token;

    impl bridge::Pushable for Token {
        fn push(self, _: *mut ()) {}
    }

    fn run() {
        let mut text = String::new();
        text.push(':');
        let mut chars = Vec::new();
        chars.push(':');
        bridge::Pushable::push(Token, std::ptr::null_mut());
    }

    mod bridge {
        pub trait Pushable {
            fn push(self, state: *mut ());
        }

        impl Pushable for String {
            fn push(self, _: *mut ()) {}
        }

        impl<T> Pushable for Vec<T> {
            fn push(self, _: *mut ()) {}
        }
    }
}

pub mod trait_bounds {
    fn generic<T: external::Inspect>(value: T) {
        external::Inspect::inspect(value);
    }

    fn object(_: &dyn external::Observe) {}
    fn opaque(_: impl external::Produce) {}
}

pub mod qualified_trait_associated_items {
    fn run<T: external::Inspect>(value: T) -> <T as external::Inspect>::Output {
        <T as external::Inspect>::inspect(value)
    }
}

pub mod existing_trait_import {
    use external::Inspect;

    fn run<T: external::Inspect>(value: T) {
        external::Inspect::inspect(value);
    }
}

pub mod ambiguous_associated_function {
    use crate::legacy as external;

    fn run() {
        external::Factory::make();
    }
}

pub mod known_associated_type {
    fn run(_: external::Factory) {
        external::Factory::make();
    }
}

pub mod normalized_trait_import {
    use self::bridge::Inspect;

    fn run<T: bridge::Inspect>(value: T) {
        bridge::Inspect::inspect(value);
    }

    mod bridge {
        pub trait Inspect {
            fn inspect(self);
        }
    }
}

pub mod aliased_trait_import {
    use external::Inspect as InspectAlias;

    fn run<T: external::Inspect>(value: T) {
        external::Inspect::inspect(value);
    }
}

pub mod aliased_trait_path {
    use external as facade;

    fn run<T: facade::Inspect>(value: T) {
        external::Inspect::inspect(value);
    }
}

pub mod normalized_conditional_reuse {
    #[cfg(all())]
    fn test_only(_: self::domain::Value) {}

    fn always(_: domain::Value) {}

    mod domain {
        pub struct Value;
    }
}

pub mod struct_literal_type_evidence {
    fn run() {
        let _ = external::Data {};
        external::Data::new();
    }
}

pub mod struct_pattern_type_evidence {
    fn run(value: external::Container) {
        let external::Data {} = value.into();
        external::Data::new();
    }
}

pub mod conditional_trait_alias {
    #[cfg(test)]
    use external::Inspect as InspectAlias;

    fn run<T: external::Inspect>(value: T) {
        external::Inspect::inspect(value);
    }
}

pub mod conditional_trait_import {
    #[cfg(test)]
    use external::Inspect;

    fn run<T: external::Inspect>(value: T) {
        external::Inspect::inspect(value);
    }
}

pub mod qualified_trait_pattern {
    fn run(value: u8) {
        let <() as external::Inspect>::TAG = value else { return };
    }
}

pub mod tuple_struct_type_evidence {
    fn run(value: external::Container) {
        let external::Wrapper(_) = value.into();
        external::Wrapper::new();
    }
}

pub mod reexported_type {
    use crate::api::PathBuf;
    fn run(_: std::path::PathBuf) {
        let _ = std::path::PathBuf::new();
    }
}

pub mod module_alias_import {
    use std::path as paths;

    use paths::PathBuf;
    fn run(_: std::path::PathBuf) {}
}

pub mod renamed_type {
    use std::path::PathBuf as FilePath;
    fn run(_: FilePath, _: std::path::PathBuf) {}
}

pub mod reexported_items {
    use crate::api::Ordering;
    use crate::api::PI;
    use crate::api::Read;
    fn run<T: std::io::Read>() -> (std::cmp::Ordering, f64) {
        (std::cmp::Ordering::Equal, std::f64::consts::PI)
    }
}

pub mod shadowed_reexport {
    use crate::api::PathBuf;
    fn run<PathBuf>(_: std::path::PathBuf) {}
}

pub mod different_definition {
    use crate::PathBuf;
    fn run(_: PathBuf, _: std::path::PathBuf) {}
}

pub mod conditional_reexport {
    #[cfg(all())]
    use crate::api::PathBuf;
    fn run(_: std::path::PathBuf) {}
}

pub mod anonymous_trait {
    use std::io::Read as _;
    fn run<T: std::io::Read>() {}
}

pub mod multiple_aliases {
    use std::path::PathBuf as FilePath;
    use std::path::PathBuf as OwnedPath;
    fn run(_: FilePath, _: OwnedPath, _: std::path::PathBuf) {}
}

pub mod prefer_original_name {
    use std::path::PathBuf;
    use std::path::PathBuf as FilePath;
    fn run(_: FilePath, _: std::path::PathBuf) {}
}

pub mod raw_alias {
    use std::path::PathBuf as r#type;
    fn run(_: r#type, _: std::path::PathBuf) {}
}

pub mod absolute_import {
    use ::std::path::PathBuf;
    fn run(_: std::path::PathBuf) {}
}

pub mod unrelated_generic {
    fn other<PathBuf>(_: PathBuf) {}
    fn run(_: std::path::PathBuf) {}
}

pub mod local_shadow {
    fn run() {
        {
            struct PathBuf;
            let _ = std::path::PathBuf::new();
        }

        let _ = std::path::PathBuf::new();
    }
}

pub mod unrelated_glob {
    use std::time::*;
    fn run(_: std::path::PathBuf) {}
}

pub mod matching_glob {
    use std::path::*;
    fn run(_: std::path::PathBuf) {}
}

pub mod conflicting_glob {
    use std::sync::atomic::*;
    fn run(_: std::cmp::Ordering) {}
}

pub mod ambiguous_globs {
    use std::cmp::*;
    use std::sync::atomic::*;
    fn run(_: std::cmp::Ordering) {}
}

pub mod unrelated_test_glob {
    fn run(_: std::path::PathBuf) {}

    #[cfg(test)]
    mod tests {
        use super::*;

        fn check() {
            run(Default::default());
        }
    }
}

pub mod observed_by_tests {
    fn run(_: std::path::PathBuf) {}

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::*;

        fn check(_: PathBuf) {}
    }
}

pub mod macro_bindings {
    m!();
    fn run(_: std::path::PathBuf, _: std::time::Duration) {}
}

pub mod local_macro_binding {
    fn run() {
        m!();
        let _ = std::mem::size_of::<std::path::PathBuf>();
    }
}

pub mod extern_crate_root {
    extern crate core as foundation;
    fn run(_: foundation::time::Duration) {}
}
