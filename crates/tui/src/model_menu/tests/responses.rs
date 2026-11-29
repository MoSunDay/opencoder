use super::common::{cfg, lock_home, right};
use crate::model_menu::{
    list::ProviderList,
    mode_config_form::ModeConfigForm,
    mode_select::{ModeMenuKind, ModeSelection},
    provider_form::{self, ProviderField, ProviderForm},
    state::ModelMenu,
    Reasoning,
};
use opencoder_core::{ConfigMode, ModeConfig};

#[test]
fn response_provider_protocol_survives_form_save_reload_and_edit() {
    let dir = tempfile::tempdir().unwrap();
    let _home = super::common::lock_home(dir.path());
    let mut form = ProviderForm::new_blank(&cfg());
    form.name = "openai".into();
    form.model_id = "gpt-6".into();
    form.base_url = "https://api.openai.com/v1".into();
    form.focus = ProviderField::Protocol;
    let (_, menu) = provider_form::handle_key(form, right());
    let Some(ModelMenu::Form(form)) = menu else {
        panic!("provider form expected")
    };
    let patch = form.build_patch().to_json();
    assert_eq!(patch["providers"]["openai"]["protocol"], "responses");
    opencoder_core::Config::save(dir.path(), &patch).unwrap();
    let config = opencoder_core::Config::load(dir.path()).unwrap();
    let mut list = ProviderList::new(&config);
    assert_eq!(
        list.entries
            .iter()
            .find(|e| e.name == "openai")
            .unwrap()
            .protocol,
        "responses"
    );
    list.selected = list
        .entries
        .iter()
        .position(|e| e.name == "openai")
        .unwrap();
    let (_, menu) = crate::model_menu::list::handle_key(list, super::common::key('e'));
    let Some(ModelMenu::Form(form)) = menu else {
        panic!("edit form expected")
    };
    assert_eq!(form.protocol, "responses");
}

#[test]
fn default_none_minimal_and_custom_effort_are_distinct_and_survive_save() {
    // `None` and `""` both mean "Shared default"; a preset or unknown custom
    // effort is kept verbatim. An explicit (non-inherited) choice is written
    // back under the Act scope of the mode form.
    for (input, expected) in [
        (None, Some("")),
        (Some(""), Some("")),
        (Some("none"), Some("none")),
        (Some("minimal"), Some("minimal")),
        (Some("Future-Effort"), Some("Future-Effort")),
    ] {
        let home = tempfile::tempdir().unwrap();
        let _isolation = lock_home(home.path());
        let mut config = cfg();
        config.reasoning_effort = input.map(str::to_owned);
        config.modes.act = Some(ModeConfig::default());
        let source = ModeSelection::new(
            config,
            ConfigMode::Act,
            ModeMenuKind::Config,
            home.path(),
            None,
        );
        let mut form = ModeConfigForm::new(source, ConfigMode::Act);
        form.reasoning_inherit = false;
        let patch = form.build_patch();
        assert_eq!(
            patch["modes"]["act"]["reasoning_effort"].as_str(),
            expected,
            "input {input:?}"
        );
    }
    assert_eq!(Reasoning::Off.label(), "default");
    assert_eq!(Reasoning::Off.next(), Reasoning::None);
    assert_eq!(Reasoning::None.next(), Reasoning::Minimal);
}
