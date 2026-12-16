//! Generated SpaceMolt command metadata.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind { Query, Mutation }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParamDef {
    pub name: &'static str,
    pub ty: &'static str,
    pub required: bool,
    pub description: Option<&'static str>,
    pub enum_values: &'static [&'static str],
    pub positional: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionDef {
    pub key: &'static str,
    pub tool: &'static str,
    pub action: &'static str,
    pub path: &'static str,
    pub kind: ActionKind,
    pub summary: Option<&'static str>,
    pub params: &'static [ParamDef],
    pub response_type: Option<&'static str>,
    pub details_type: Option<&'static str>,
}

include!(concat!(env!("OUT_DIR"), "/actions.gen.rs"));

pub fn find_action(key: &str) -> Option<&'static ActionDef> { ACTIONS.iter().find(|a| a.key == key) }

pub fn find_action_parts(tool: &str, action: &str) -> Option<&'static ActionDef> {
    ACTIONS.iter().find(|d| d.tool == tool && d.action == action)
}

pub fn is_mutation(tool: &str, action: &str) -> Option<bool> {
    find_action_parts(tool, action).map(|d| d.kind == ActionKind::Mutation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_catalog_is_populated_and_keyed() {
        assert!(ACTIONS.len() > 200);
        for a in ACTIONS {
            assert_eq!(a.key, format!("{}/{}", a.tool, a.action));
            assert_eq!(a.path, format!("/api/v2/{}", a.key));
        }
    }

    #[test]
    fn known_actions_have_expected_kind() {
        for (k, exp) in [
            ("spacemolt/jump", ActionKind::Mutation),
            ("spacemolt/mine", ActionKind::Mutation),
            ("spacemolt/get_status", ActionKind::Query),
        ] {
            assert_eq!(find_action(k).map(|a| a.kind), Some(exp));
        }
    }

    #[test]
    fn known_params_are_exposed() {
        for (action, expected) in [
            ("spacemolt/jump", &["id"][..]),
            ("spacemolt/buy", &["id", "quantity"][..]),
            ("spacemolt_market/create_buy_order", &["item_id"][..]),
        ] {
            let def = find_action(action).expect(action);
            for p in expected { assert!(def.params.iter().any(|x| x.name == *p)); }
        }
    }

    #[test]
    fn bulk_array_object_params_keep_element_shapes() {
        let param_ty = |key, name| find_action(key)?.params.iter().find(|p| p.name == name).map(|p| p.ty);
        assert_eq!(param_ty("spacemolt_storage/deposit", "items"), Some("{ item_id: string; quantity: integer }[]"));
        assert_eq!(param_ty("spacemolt_market/create_sell_order", "orders"), Some("{ item_id: string; price_each: integer; quantity: integer }[]"));
        assert_eq!(
            param_ty("spacemolt/craft", "jobs"),
            Some("{ deliver_to?: string; facility_id?: string; items?: { item_id: string; quantity: integer }[]; label?: string; output_package_label?: string; package_id?: string; package_ids?: string[]; preset?: string; quantity?: integer; recipe_id: string; source?: string; target?: string }[]")
        );
    }

    #[test]
    fn array_of_enum_params_parenthesize_union_element_type() {
        let types = find_action("spacemolt/get_notifications").unwrap().params.iter().find(|p| p.name == "types").unwrap();
        assert_eq!(types.ty, "(\"chat\" | \"combat\" | \"trade\" | \"market\" | \"crafting\" | \"observation\" | \"system\")[]");
    }

    #[test]
    fn latest_spec_version_is_exposed() {
        assert!(GENERATED_SPEC_VERSION.starts_with('v') && GENERATED_SPEC_VERSION.len() > 1);
    }

    #[test]
    fn actions_expose_response_and_details_types() {
        let find_route = find_action("spacemolt/find_route").unwrap();
        assert_eq!((find_route.response_type, find_route.details_type), (Some("FindRouteResponse"), None));
        let jump = find_action("spacemolt/jump").unwrap();
        assert_eq!((jump.response_type, jump.details_type), (None, Some("JumpCommandResponse")));
        assert!(ACTIONS.iter().filter(|a| a.details_type.is_some()).all(|a| a.kind == ActionKind::Mutation));
    }
}
