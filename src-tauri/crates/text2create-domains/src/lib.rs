//! The engineering domains of the Project IR (ADR-0014, ADR-0029, ADR-0030).
//!
//! Each domain is a compiled-in codec that defines entity kinds with typed
//! payloads and the rules that span them. [`registry`] returns the domain
//! registry of the application, with every domain of this build.
//!
//! This crate has no Tauri dependency.

pub mod electronics;
pub mod embedded;

use text2create_ir::domain::DomainRegistry;

/// The domains of the application, besides the built-in `core` domain.
pub fn registry() -> DomainRegistry {
    DomainRegistry::new()
        .register(electronics::Electronics)
        .and_then(|registry| registry.register(embedded::Embedded))
        .expect("the domains of this build are valid")
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_registry_has_every_domain_of_this_build() {
        let registry = super::registry();
        let electronics = registry.get("electronics").unwrap();
        assert_eq!(electronics.version(), 1);
        assert_eq!(electronics.entity_kinds(), ["board", "component", "net"]);
        let embedded = registry.get("embedded").unwrap();
        assert_eq!(embedded.version(), 1);
        assert_eq!(embedded.entity_kinds(), ["build", "firmware"]);
        assert_eq!(embedded.artifact_kinds(), ["sketch", "source"]);
        assert_eq!(
            embedded.action_kinds(),
            ["compile_firmware", "generate_firmware"]
        );
        assert_eq!(embedded.check_kinds(), ["compile"]);
    }
}
