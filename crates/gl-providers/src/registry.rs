//! Provider registry and the manual (user-entered) provider.

use crate::{
    amazon::AmazonProvider,
    emulator::EmulatorProvider,
    epic::EpicProvider,
    gog::GogProvider,
    itch::ItchProvider,
    registry_stores::{BattlenetProvider, EaProvider},
    steam::SteamProvider,
    ubisoft::UbisoftProvider,
    xbox::XboxProvider,
};
use gl_core::{Capability, DiscoveredGame, Provider, ProviderId, Result, ScanOptions};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Default, Clone)]
pub struct ProviderRegistry {
    providers: BTreeMap<ProviderId, Arc<dyn Provider>>,
}

impl ProviderRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a provider, replacing any existing one with the same id.
    pub fn register(&mut self, provider: Arc<dyn Provider>) {
        self.providers.insert(provider.id(), provider);
    }

    pub fn get(&self, id: &ProviderId) -> Option<Arc<dyn Provider>> {
        self.providers.get(id).cloned()
    }

    /// All providers ordered by id.
    pub fn all(&self) -> Vec<Arc<dyn Provider>> {
        self.providers.values().cloned().collect()
    }
}

/// Games come from user entries; nothing is scanned.
#[derive(Default)]
pub struct ManualProvider;

impl Provider for ManualProvider {
    fn id(&self) -> ProviderId {
        ProviderId::new(ProviderId::MANUAL)
    }

    fn name(&self) -> &'static str {
        "Manual"
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![Capability::Launch]
    }

    fn scan_installed(&self, _opts: &ScanOptions) -> Result<Vec<DiscoveredGame>> {
        Ok(Vec::new())
    }
}

pub fn default_registry() -> ProviderRegistry {
    let mut r = ProviderRegistry::new();
    r.register(Arc::new(SteamProvider::new()));
    r.register(Arc::new(EpicProvider::new()));
    r.register(Arc::new(GogProvider::new()));
    r.register(Arc::new(ItchProvider::new()));
    r.register(Arc::new(XboxProvider::new()));
    r.register(Arc::new(AmazonProvider::new()));
    r.register(Arc::new(crate::humble::HumbleProvider));
    r.register(Arc::new(UbisoftProvider::new()));
    r.register(Arc::new(EaProvider::new()));
    r.register(Arc::new(BattlenetProvider::new()));
    r.register(Arc::new(EmulatorProvider::new()));
    r.register(Arc::new(ManualProvider));
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use gl_core::Error;

    #[test]
    fn default_registry_has_providers() {
        let r = default_registry();
        let ids: Vec<_> = r.all().iter().map(|p| p.id().0).collect();
        assert_eq!(
            ids,
            [
                "amazon",
                "battlenet",
                "ea",
                "emu",
                "epic",
                "gog",
                "humble",
                "itch",
                "manual",
                "steam",
                "ubisoft",
                "xbox"
            ]
        );
        assert_eq!(r.get(&ProviderId::new("steam")).unwrap().name(), "Steam");
        assert_eq!(r.get(&ProviderId::new("gog")).unwrap().name(), "GOG");
        assert!(r.get(&ProviderId::new("nope")).is_none());
    }

    #[test]
    fn register_replaces_same_id() {
        let mut r = ProviderRegistry::new();
        r.register(Arc::new(ManualProvider));
        r.register(Arc::new(ManualProvider));
        assert_eq!(r.all().len(), 1);
    }

    #[test]
    fn manual_scans_nothing_and_has_no_owned_list() {
        let m = ManualProvider;
        assert!(
            m.scan_installed(&ScanOptions::default())
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            m.list_owned(&Default::default()),
            Err(Error::Unsupported(_))
        ));
    }
}
