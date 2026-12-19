use ysm_core::effects::EffectCatalog;

#[test]
fn imports_every_effect_and_resolves_its_parameter_fields() {
    let catalog = EffectCatalog::get();
    assert_eq!(catalog.skills().len(), 240);
    assert_eq!(catalog.buffs().len(), 95);
    assert_eq!(catalog.skill_overrides().len(), 17);

    for (definitions, prefix, range) in [
        (catalog.skills().collect::<Vec<_>>(), "var", 1..=20),
        (catalog.skill_overrides().collect::<Vec<_>>(), "var", 1..=20),
        (catalog.buffs().collect::<Vec<_>>(), "value_", 0..=19),
    ] {
        for effect in definitions {
            assert!(!effect.label.is_empty());
            assert!(!effect.description.is_empty());
            let mut previous_index = None;
            for field in effect.vars.iter().flatten() {
                let index = field.column.strip_prefix(prefix).unwrap().parse::<i32>().unwrap();
                assert!(range.contains(&index));
                assert!(previous_index.is_none_or(|previous| previous < index));
                assert!(!field.label.is_empty());
                assert!(field.time_storage_per_second.is_none_or(|scale| scale.is_finite() && scale > 0.0));
                assert!(field.options.iter().all(|option| !option.label.is_empty()));
                assert!(field.mask.iter().all(|bit| bit.value.count_ones() == 1 && !bit.label.is_empty()));
                previous_index = Some(index);
            }
        }
    }
}

#[test]
fn documents_client_only_effects_and_additional_live_database_ids() {
    let catalog = EffectCatalog::get();
    for effect_type in [133, 134, 321, 322, 503, 604, 10033, 10034, 10047] {
        assert!(catalog.skill(effect_type, 0).is_some(), "missing skill effect {effect_type}");
    }
    for effect_type in [95, 3131, 3322] {
        assert!(catalog.buff(effect_type).unwrap().vars.is_none());
    }
    let auto_pick = catalog.skill(10047, 0).unwrap().vars.as_ref().unwrap();
    assert_eq!(auto_pick.len(), 1);
    assert_eq!(auto_pick[0].column, "var1");
    assert_eq!(auto_pick[0].label, "Pickup Range (meters)");
    assert!(catalog.skill(604, 0).unwrap().vars.as_ref().unwrap().is_empty());
}

#[test]
fn specific_skill_description_and_alias_fields_take_precedence() {
    let catalog = EffectCatalog::get();
    let generic = catalog.skill(0, 0).unwrap();
    let sword = catalog.skill(0, 1181).unwrap();
    let crossbow = catalog.skill(0, 1157).unwrap();
    assert_eq!(generic.enum_name.as_deref(), Some("EF_MISC"));
    assert!(sword.label.contains("Dual Sword"));
    assert!(crossbow.label.contains("Crossbow"));
    assert_eq!(sword.vars, crossbow.vars);
    assert_ne!(sword.vars, generic.vars);
}

#[test]
fn undefined_mapping_is_distinct_from_a_parameterless_effect() {
    let catalog = EffectCatalog::get();
    assert!(catalog.skill(1, 0).unwrap().vars.is_none());
    assert!(catalog.buff(0).unwrap().vars.is_none());
    assert!(catalog.skill(601, 0).unwrap().vars.as_ref().unwrap().is_empty());
    assert!(catalog.skill(991_000, 0).is_none());
    assert!(catalog.buff(991_000).is_none());
}

#[test]
fn loads_masks_named_options_buff_references_and_time_units() {
    let catalog = EffectCatalog::get();
    let skill = catalog.skill(3, 0).unwrap();
    let fields = skill.vars.as_ref().unwrap();
    let mask = &fields[0].mask;
    assert_eq!(mask, catalog.mask("ParameterFlags"));
    assert_eq!(mask[0].label, "Strength");
    assert!(!mask.iter().any(|bit| bit.value == 1 << 29));
    assert!(mask.iter().any(|bit| bit.value == 1 << 30 && bit.label == "Max Weight"));

    let state = catalog.buff(36).unwrap();
    let fields = state.vars.as_ref().unwrap();
    assert!(fields[0].buff_reference);
    assert_eq!(fields.iter().find(|field| field.column == "value_4").unwrap().time_storage_per_second, Some(100.0));
    assert_eq!(
        fields.iter().find(|field| field.column == "value_8").unwrap().options,
        catalog.options("WeaponClassOptions")
    );
}
