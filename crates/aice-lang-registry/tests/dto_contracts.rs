use aice_lang_registry::traits::{
    DepEdge as TraitDepEdge, DepKind as TraitDepKind, RelationKind as TraitRelationKind,
    SiblingHit as TraitSiblingHit,
};
use aice_lang_registry::{DepEdge, DepKind, RelationKind, SiblingHit};

#[test]
fn dep_edge_constructors_and_bridge_fields_work() {
    let plain = DepEdge::new("src/a.php", "use:App\\Foo", DepKind::Import);
    assert_eq!(plain.bridge_tool, None);
    assert!(plain.imported_symbols.is_empty());

    let bridge: TraitDepEdge = DepEdge::bridge(
        "OrderController::show",
        "templates/order/show.html.twig",
        TraitDepKind::TemplateRender,
        "symfony-twig",
        vec!["order".to_string(), "totalAmount".to_string()],
    );
    assert_eq!(bridge.kind, DepKind::TemplateRender);
    assert_eq!(bridge.bridge_tool, Some("symfony-twig"));
    assert_eq!(bridge.imported_symbols, vec!["order", "totalAmount"]);

    let all_kinds = [
        DepKind::Import,
        DepKind::TypeRef,
        DepKind::Call,
        DepKind::SchemaRef,
        DepKind::TemplateRender,
        DepKind::TemplateVar,
        DepKind::SchemaQuery,
        DepKind::RouteRef,
    ];
    assert_eq!(all_kinds.len(), 8);
}

#[test]
fn relation_kind_and_sibling_hit_tags() {
    assert_eq!(RelationKind::DupSymbol.tag(), "dup-symbol");
    assert_eq!(RelationKind::TwigVar.tag(), "twig-var");
    assert_eq!(RelationKind::TemplateVar.tag(), "template-var");
    assert_eq!(RelationKind::MirrorImpl.tag(), "mirror-impl");
    assert_eq!(RelationKind::Test.tag(), "test");
    assert_eq!(TraitRelationKind::SameName.tag(), "same-name");

    let hit: TraitSiblingHit = SiblingHit {
        path: "templates/order/invoice.html.twig".to_string(),
        line: 22,
        symbol: "totalAmount".to_string(),
        kind: RelationKind::TwigVar,
        detail: Some("$totalAmount".to_string()),
        score: 95,
    };
    assert_eq!(hit.format_tag(), "twig-var:$totalAmount");

    let plain_hit = SiblingHit {
        path: "src/Controller/AdminOrderController.php".to_string(),
        line: 39,
        symbol: "show".to_string(),
        kind: RelationKind::DupSymbol,
        detail: None,
        score: 100,
    };
    assert_eq!(plain_hit.format_tag(), "dup-symbol");
}
