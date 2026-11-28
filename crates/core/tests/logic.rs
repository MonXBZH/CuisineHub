//! Portage de `maquette/logic.check.js` : mêmes scénarios, sur les données de démo.

mod common;

use chrono::Days;
use common::{Demo, day, parts, q, today};
use cuisine_core::{
    Availability, ExtraItem, ImportOutcome, ImportedTickets, MachineIssue, MachineSetting,
    OnDuplicate, PlanEntry, ProductId, Program, Qty, QuickCards, Recipe, Slot, StepDirection,
    Stock, StockEntry, Unit, allocate, check, check_machine, import_ticket, match_label, normalize,
    parse_ticket, plan_needs, qty_from_label, shopping,
};

fn pid(id: &str) -> ProductId {
    ProductId::from(id)
}

fn entry(id: &str, recipe: &str, servings: u32) -> PlanEntry {
    PlanEntry {
        id: id.into(),
        day: today(),
        slot: Slot::Soir,
        recipe: recipe.into(),
        servings: parts(servings),
        done: false,
    }
}

// ---------- Faisabilité ----------

#[test]
fn crepes_are_feasible_with_demo_stock() {
    let d = Demo::load();
    assert!(check(d.recipe("pate-crepes"), parts(6), &d.stock).is_feasible());
}

#[test]
fn houmous_only_misses_tahini() {
    let d = Demo::load();
    let f = check(d.recipe("houmous"), parts(6), &d.stock);
    let missing: Vec<_> = f.missing.iter().map(|m| m.product.as_str()).collect();
    assert_eq!(missing, ["tahini"]);
}

#[test]
fn compote_reports_quantity_to_buy() {
    let d = Demo::load();
    let f = check(d.recipe("compote"), parts(4), &d.stock);
    assert_eq!(f.missing[0].lack, q(400));
}

#[test]
fn doubling_crepes_is_no_longer_feasible() {
    let d = Demo::load();
    assert!(!check(d.recipe("pate-crepes"), parts(12), &d.stock).is_feasible());
}

#[test]
fn needs_scale_with_servings() {
    let d = Demo::load();
    let needs = d.recipe("pate-crepes").needs(parts(3));
    let eggs = needs
        .iter()
        .find(|n| n.product == pid("oeuf"))
        .expect("œufs");
    assert_eq!(eggs.qty, Qty::from_hundredths(150));
}

#[test]
fn untracked_ingredients_do_not_block() {
    let recipe: Recipe = serde_json::from_value(serde_json::json!({
        "id": "test", "title": "Test", "servings": 2, "minutes": 5,
        "provenance": { "origin": "own" }, "visibility": "private",
        "ingredients": [{ "label": "1 pincée de sel" }, { "tracked": { "product": "oeuf", "qty": 2 } }],
        "steps": []
    }))
    .expect("recette valide");
    let needs = recipe.needs(parts(4));
    assert_eq!(needs.len(), 1);
    assert_eq!((needs[0].product.as_str(), needs[0].qty), ("oeuf", q(4)));
}

#[test]
fn availability_distinguishes_ready_probable_missing_and_untracked() {
    let d = Demo::load();
    let status = |id: &str| Availability::of(d.recipe(id), d.recipe(id).servings, &d.stock);
    assert_eq!(status("pate-crepes"), Availability::Ready);
    assert_eq!(status("houmous"), Availability::Missing { count: 1 });

    let mut recipe = d.recipe("pate-crepes").clone();
    recipe.ingredients.push(
        serde_json::from_value(serde_json::json!({ "label": "vanille" })).expect("ingrédient"),
    );
    assert_eq!(
        Availability::of(&recipe, parts(6), &d.stock),
        Availability::Probable { unverified: 1 }
    );

    recipe.ingredients.retain(|i| i.tracked.is_none());
    assert_eq!(
        Availability::of(&recipe, parts(6), &d.stock),
        Availability::Untracked
    );
}

// ---------- Courses ----------

fn shopping_plan() -> Vec<PlanEntry> {
    vec![
        entry("a", "risotto-champignons", 4),
        entry("b", "veloute-poireaux", 4),
        PlanEntry {
            done: true,
            ..entry("c", "puree", 4)
        },
    ]
}

#[test]
fn shopping_rounds_to_packs_and_skips_what_is_in_stock() {
    let d = Demo::load();
    let list = shopping(&shopping_plan(), &d.recipes, &d.stock, &d.catalog, &[]);
    let find = |p: &str| list.iter().find(|x| x.product == pid(p));

    let champ = find("champignon").expect("champignons à acheter");
    assert_eq!((champ.lack, champ.packs), (q(250), 1));
    assert!(find("oignon").is_none(), "oignon en stock");
    assert!(
        find("pdt").is_none(),
        "purée déjà cuisinée et 400 g disponibles"
    );
    assert!(find("creme").is_none(), "100 ml demandés, 150 ml en stock");
}

#[test]
fn manual_extra_is_bought_on_top_of_plan() {
    let d = Demo::load();
    let extras = [ExtraItem {
        product: pid("creme"),
        qty: q(200),
    }];
    let list = shopping(&shopping_plan(), &d.recipes, &d.stock, &d.catalog, &extras);
    let creme = list
        .iter()
        .find(|x| x.product == pid("creme"))
        .expect("crème");
    assert_eq!(creme.lack, q(200));
}

#[test]
fn plan_needs_links_ingredient_to_recipes() {
    let d = Demo::load();
    let needs = plan_needs(&shopping_plan(), &d.recipes);
    assert_eq!(needs[&pid("bouillon")].uses.len(), 2);
}

// ---------- Cuisson ----------

#[test]
fn cooking_consumes_stock_without_going_negative() {
    let d = Demo::load();
    let mut after = d.stock.clone();
    after.cook(d.recipe("pate-crepes"), parts(6));
    assert_eq!(after.qty(&pid("oeuf")), q(2));
    assert_eq!(d.stock.qty(&pid("oeuf")), q(5), "stock d'origine intact");

    let mut low = Stock::default();
    low.insert(
        pid("oeuf"),
        StockEntry {
            qty: q(1),
            expires: None,
        },
    );
    low.cook(d.recipe("pate-crepes"), parts(6));
    assert_eq!(low.qty(&pid("oeuf")), Qty::ZERO);
}

// ---------- Tickets ----------

#[test]
fn reads_quantity_from_ticket_labels() {
    assert_eq!(qty_from_label("PDT CONSO 2.5KG", Unit::G), Some(q(2500)));
    assert_eq!(
        qty_from_label("LAIT 1/2 ECR UHT 6X1L", Unit::Ml),
        Some(q(6000))
    );
    assert_eq!(qty_from_label("OEUFS PA X12", Unit::Pc), Some(q(12)));
    assert_eq!(qty_from_label("CR LIQ 30% 20CL", Unit::Ml), Some(q(200)));
    assert_eq!(
        qty_from_label("PDT CONSO 2.5KG", Unit::Ml),
        None,
        "kg pour un liquide"
    );
}

#[test]
fn matches_ticket_labels_to_products() {
    let d = Demo::load();
    let m = |raw: &str| match_label(raw, &d.catalog, &d.aliases);

    let exact = m("PDT CONSO 2.5KG");
    assert_eq!(exact.product, Some(pid("pdt")));
    assert!((exact.confidence - 1.0).abs() < f32::EPSILON);
    assert_eq!(exact.key, "PDT CONSO");
    assert_eq!(m("LAIT 1/2 ECR UHT 6X1L").product, Some(pid("lait")));
    assert_eq!(m("LAIT COCO 40CL").product, Some(pid("lait_coco")));
    assert_eq!(m("POMMES GOLDEN 1.5KG").product, Some(pid("pomme")));
    assert_eq!(m("CHAMP PARIS BLC 500G").product, Some(pid("champignon")));
    assert_eq!(m("ESSUIE TOUT X6").product, None);
    assert!(
        m("CHAMP PARIS BLC 500G").confidence < 0.8,
        "une devinette reste à relire"
    );
}

#[test]
fn ligature_oe_is_normalized_for_matching() {
    assert_eq!(normalize("Œuf"), "OEUF");
    assert_eq!(normalize("crème fraîche, épaisse"), "CREME FRAICHE EPAISSE");

    // Sans alias ni tag, « OEUFS » doit quand même retrouver « Œuf ».
    let d = Demo::load();
    let mut catalog = d.catalog.clone();
    catalog.get_mut(&pid("oeuf")).expect("œuf").tags.clear();
    let m = match_label("OEUFS BIO X6", &catalog, &cuisine_core::Aliases::default());
    assert_eq!(m.product, Some(pid("oeuf")));
}

#[test]
fn ticket_import_is_idempotent() {
    let d = Demo::load();
    let ticket = &d.tickets[1];
    let lines = parse_ticket(ticket, &d.catalog, &d.aliases);
    let cream = lines
        .iter()
        .find(|l| l.raw.starts_with("CR LIQ"))
        .expect("crème");
    assert_eq!(cream.qty, q(400), "2 × 20 cl");

    let reviewed: Vec<_> = lines
        .iter()
        .map(cuisine_core::ReviewLine::to_reviewed)
        .collect();
    let mut stock = d.stock.clone();
    let mut imported = ImportedTickets::default();

    let first = import_ticket(
        &mut stock,
        &mut imported,
        &d.catalog,
        &ticket.id,
        &reviewed,
        today(),
    );
    assert!(matches!(first, ImportOutcome::Imported { .. }));
    assert_eq!(stock.qty(&pid("pdt")), q(4000));
    assert_eq!(
        stock.get(&pid("poulet")).and_then(|e| e.expires),
        today().checked_add_days(Days::new(4))
    );

    let second = import_ticket(
        &mut stock,
        &mut imported,
        &d.catalog,
        &ticket.id,
        &reviewed,
        today(),
    );
    assert_eq!(second, ImportOutcome::AlreadyImported);
    assert_eq!(stock.qty(&pid("pdt")), q(4000), "pas de double import");
}

// ---------- Ajout manuel ----------

#[test]
fn adding_to_depleted_product_resets_expiry() {
    let d = Demo::load();
    let old = today().checked_add_days(Days::new(5));
    let mut stock = Stock::default();
    stock.insert(
        pid("pdt"),
        StockEntry {
            qty: Qty::ZERO,
            expires: old,
        },
    );
    stock.add(&d.catalog, &pid("pdt"), q(2000), today());
    let e = stock.get(&pid("pdt")).expect("pdt");
    assert_eq!(
        (e.qty, e.expires),
        (q(2000), today().checked_add_days(Days::new(30)))
    );
}

#[test]
fn adding_to_remaining_stock_keeps_closest_expiry() {
    let d = Demo::load();
    let old = today().checked_add_days(Days::new(5));
    let mut stock = Stock::default();
    stock.insert(
        pid("pdt"),
        StockEntry {
            qty: q(500),
            expires: old,
        },
    );
    stock.add(&d.catalog, &pid("pdt"), q(2000), today());
    let e = stock.get(&pid("pdt")).expect("pdt");
    assert_eq!((e.qty, e.expires), (q(2500), old));
}

#[test]
fn adding_unknown_product_creates_it() {
    let d = Demo::load();
    let mut stock = Stock::default();
    stock.add(&d.catalog, &pid("neuf"), q(3), today());
    assert_eq!(stock.qty(&pid("neuf")), q(3));
}

// ---------- Cartes d'ajout rapide ----------

fn seven_cards() -> QuickCards {
    let mut cards = QuickCards::default();
    let items = [
        ("pdt", 2000),
        ("carotte", 1000),
        ("oignon", 500),
        ("pomme", 1500),
        ("potiron", 1500),
        ("poireau", 3),
        ("citron", 4),
    ];
    for (t, (p, n)) in (1..).zip(items) {
        cards
            .save(&pid(p), q(n), common::at(t), OnDuplicate::Report)
            .expect("pas de doublon");
    }
    cards
}

fn card_qty(cards: &QuickCards, product: &str) -> Qty {
    cards.find_by_product(&pid(product)).expect("carte").qty
}

#[test]
fn all_cards_are_kept_and_recent_shows_six() {
    let cards = seven_cards();
    assert_eq!(cards.len(), 7);
    let recent: Vec<_> = cards
        .recent(Some(6))
        .iter()
        .map(|c| c.product.as_str())
        .collect();
    assert_eq!(recent[5], "carotte", "la plus ancienne sort des 6 récentes");
}

#[test]
fn duplicate_card_is_reported_and_nothing_changes() {
    let mut cards = seven_cards();
    let before = cards.clone();
    let dup = cards
        .save(&pid("pdt"), q(5000), common::at(8), OnDuplicate::Report)
        .expect_err("doublon");
    assert_eq!(dup.existing.qty, q(2000));
    assert_eq!(cards, before);
}

#[test]
fn replacing_a_card_keeps_its_id() {
    let mut cards = seven_cards();
    let old_id = cards.find_by_product(&pid("pdt")).expect("pdt").id.clone();
    let id = cards
        .save(&pid("pdt"), q(5000), common::at(8), OnDuplicate::Replace)
        .expect("remplacée");
    assert_eq!(cards.len(), 7);
    assert_eq!(id, old_id);
    assert_eq!(card_qty(&cards, "pdt"), q(5000));
}

#[test]
fn used_card_moves_to_front() {
    let mut cards = seven_cards();
    let id = cards.find_by_product(&pid("pdt")).expect("pdt").id.clone();
    assert!(cards.mark_used(&id, common::at(9)));
    assert_eq!(cards.recent(Some(6))[0].product, pid("pdt"));
}

#[test]
fn card_steps_by_500_and_never_below_one_step() {
    let cards = seven_cards();
    let id = cards.find_by_product(&pid("pdt")).expect("pdt").id.clone();

    let mut up = cards.clone();
    up.step(&id, StepDirection::Up, Unit::G);
    assert_eq!(card_qty(&up, "pdt"), q(2500));

    let mut down = cards.clone();
    down.step(&id, StepDirection::Down, Unit::G);
    assert_eq!(card_qty(&down, "pdt"), q(1500));
}

#[test]
fn card_step_floor_alignment_and_pieces() {
    let single = |qty: u64, dir: StepDirection, unit: Unit| {
        let mut cards = QuickCards::default();
        let id = cards
            .save(&pid("x"), q(qty), common::at(1), OnDuplicate::Report)
            .expect("carte");
        cards.step(&id, dir, unit);
        card_qty(&cards, "x")
    };
    assert_eq!(
        single(500, StepDirection::Down, Unit::G),
        q(500),
        "jamais sous 500 g"
    );
    assert_eq!(
        single(250, StepDirection::Up, Unit::G),
        q(500),
        "aligné sur le pas"
    );
    assert_eq!(
        single(3, StepDirection::Up, Unit::Pc),
        q(4),
        "à la pièce : +1"
    );
}

// ---------- Planning cumulé ----------

#[test]
fn allocation_is_chronological_and_cumulative() {
    let d = Demo::load();
    let plan = [
        PlanEntry {
            day: day(2026, 12, 2),
            slot: Slot::Midi,
            ..entry("b", "puree", 4)
        },
        PlanEntry {
            day: day(2026, 12, 1),
            slot: Slot::Soir,
            ..entry("a", "veloute-poireaux", 4)
        },
    ];
    let mut stock = d.stock.clone();
    stock.insert(
        pid("poireau"),
        StockEntry {
            qty: q(2),
            expires: None,
        },
    );
    stock.insert(
        pid("pdt"),
        StockEntry {
            qty: q(1200),
            expires: None,
        },
    );

    let al = allocate(&plan, &d.recipes, &stock);
    assert!(
        al["a"].is_feasible(),
        "velouté (1er) : 400 g de pdt sur 1,2 kg"
    );
    let lacks: Vec<_> = al["b"]
        .missing
        .iter()
        .map(|m| (m.product.as_str(), m.lack))
        .collect();
    assert_eq!(
        lacks,
        [("pdt", q(200))],
        "purée (2e) : il reste 800 g, il en faut 1 kg"
    );
    assert!(
        check(d.recipe("puree"), parts(4), &stock).is_feasible(),
        "seule, faisable"
    );
}

#[test]
fn allocation_orders_lunch_before_dinner_on_same_day() {
    let d = Demo::load();
    let mut stock = d.stock.clone();
    stock.insert(
        pid("pdt"),
        StockEntry {
            qty: q(1000),
            expires: None,
        },
    );
    let plan = [
        PlanEntry {
            slot: Slot::Soir,
            ..entry("soir", "puree", 4)
        },
        PlanEntry {
            slot: Slot::Midi,
            ..entry("midi", "puree", 4)
        },
    ];
    let al = allocate(&plan, &d.recipes, &stock);
    assert!(al["midi"].is_feasible());
    assert!(!al["soir"].is_feasible());
}

// ---------- Règles machine ----------

fn manual(seconds: u32, speed: u8, temperature: u16) -> MachineSetting {
    MachineSetting {
        program: Program::Manuel,
        seconds,
        speed,
        temperature,
        reverse: false,
    }
}

#[test]
fn machine_rules_accept_valid_and_reject_unsafe_settings() {
    assert_eq!(check_machine(&manual(300, 2, 100)), [] as [MachineIssue; 0]);
    let heated: Vec<_> = check_machine(&manual(300, 5, 100))
        .iter()
        .map(ToString::to_string)
        .collect();
    assert!(heated.contains(&"En chauffe, vitesse 3 maximum".to_owned()));
    assert!(
        check_machine(&manual(60, 1, 42))[0]
            .to_string()
            .contains("42 °C")
    );

    let knead = MachineSetting {
        program: Program::Petrir,
        ..manual(300, 4, 0)
    };
    assert_eq!(check_machine(&knead).len(), 1);
}

#[test]
fn unknown_program_must_be_done_by_hand() {
    let err = "trancheuse"
        .parse::<Program>()
        .expect_err("programme inconnu");
    assert!(err.to_string().contains("à la main"));
}

#[test]
fn all_demo_recipe_settings_are_within_machine_rules() {
    let d = Demo::load();
    for r in d.recipes.values() {
        for s in &r.steps {
            if let Some(m) = &s.machine {
                assert_eq!(
                    check_machine(m),
                    [] as [MachineIssue; 0],
                    "{} : {}",
                    r.title,
                    s.text
                );
            }
        }
    }
}

// ---------- Affichage ----------

#[test]
fn formats_quantities_for_display() {
    assert_eq!(q(1500).display(Unit::G).to_string(), "1,5 kg");
    assert_eq!(q(250).display(Unit::Ml).to_string(), "25 cl");
    assert_eq!(q(6).display(Unit::Pc).to_string(), "6");
}

// ---------- Cas limites (relecture du portage) ----------

#[test]
fn zero_quantity_in_label_is_ignored() {
    assert_eq!(qty_from_label("PDT 0G", Unit::G), None);
    assert_eq!(qty_from_label("OEUFS X0", Unit::Pc), None);
}

#[test]
fn ticket_line_without_usable_quantity_counts_one_pack() {
    let d = Demo::load();
    let ticket: cuisine_core::Ticket = serde_json::from_value(serde_json::json!({
        "id": "T-test", "lines": [{ "raw": "PDT CONSO 0KG", "count": 0 }]
    }))
    .expect("ticket");
    let lines = parse_ticket(&ticket, &d.catalog, &d.aliases);
    assert_eq!(
        (lines[0].count, lines[0].qty),
        (1, q(2500)),
        "un sac de 2,5 kg"
    );
}

#[test]
fn label_unit_followed_by_accented_letter_is_read() {
    // Comme en JS : seules les lettres ASCII forment un mot pour la frontière \b.
    assert_eq!(qty_from_label("EAU 500GÉ", Unit::G), Some(q(500)));
}

#[test]
fn zero_shelf_life_sets_no_expiry() {
    let mut d = Demo::load();
    d.catalog.get_mut(&pid("sel")).expect("sel").shelf_days = Some(0);
    let mut stock = Stock::default();
    stock.add(&d.catalog, &pid("sel"), q(500), today());
    assert_eq!(stock.get(&pid("sel")).and_then(|e| e.expires), None);
}

#[test]
fn loading_cards_keeps_one_per_product() {
    let cards = seven_cards();
    let last = cards.recent(None)[0].clone();
    let loaded: QuickCards = cards
        .iter()
        .cloned()
        .chain(std::iter::once(cuisine_core::QuickCard {
            qty: q(9),
            ..last
        }))
        .collect();
    assert_eq!(loaded.len(), 7);
    assert_eq!(
        card_qty(&loaded, "citron"),
        q(9),
        "la dernière carte chargée gagne"
    );
}

#[test]
fn stepping_a_huge_card_does_not_overflow() {
    let mut cards = QuickCards::default();
    let id = cards
        .save(&pid("x"), Qty::MAX, common::at(1), OnDuplicate::Report)
        .expect("carte");
    assert!(cards.step(&id, StepDirection::Up, Unit::G));
    assert!(card_qty(&cards, "x") >= Qty::MAX.saturating_sub(q(500)));
}
