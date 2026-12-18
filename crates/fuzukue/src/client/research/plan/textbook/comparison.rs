//! Offline, replayable measurement fixture. The two labels identify scripts
//! with planted defects, never model outputs, prices or performance.
use super::*;
use std::collections::BTreeMap;
use std::io::Write;

const FACTS: [&str; 3] = ["Dawn = 1 m", "Evening = 3 m", "Rise = 2 m"];
const TITLES: [&str; 3] = ["1.1 Dawn", "1.2 Evening", "2.1 Rise"];
const BUDGET_IN: usize = 12 * 1024;
const BUDGET_OUT: usize = 8192;
const NOTICE: &str =
    "Synthetic harness check only. Scripted outputs and cost units. No model performance measured.";

#[derive(Default, Serialize)]
struct Metrics {
    factual_errors: usize,
    citation_errors: usize,
    sequencing_errors: usize,
    consistency_errors: usize,
    input_bytes: usize,
    output_bytes: usize,
    synthetic_cost_units: usize,
    human_repair_seconds: Option<u64>,
}

impl Metrics {
    fn record(&mut self, input: &str, output: &str) -> Result<()> {
        ensure!(input.len() <= BUDGET_IN && output.len() <= BUDGET_OUT);
        self.input_bytes += input.len();
        self.output_bytes += output.len();
        self.synthetic_cost_units += input.len() + 2 * output.len();
        Ok(())
    }

    fn assess(&mut self, plan: &Plan, i: usize, expected: &Passage) {
        let step = &plan.steps[i];
        let s = step.section.as_ref().unwrap();
        let (body, citation) = claim(step.text());
        self.factual_errors += usize::from(body != FACTS[i]);
        self.citation_errors += usize::from(citation != Some(expected.tag.as_str()));
        for item in plan.findings(i, step.text(), &s.passages) {
            match item.message {
                "book-missing" => self.sequencing_errors += 1,
                "book-duplicate" | "book-notation-drift" | "book-conflict" => {
                    self.consistency_errors += 1
                }
                _ => {}
            }
        }
    }
}

fn fixture() -> Plan {
    let mut p = Plan {
        revision: 1,
        artifact: "Tides in two chapters".into(),
        book: Some(Book {
            audience: "Beginners".into(),
            goals: "Calculate the rise between readings".into(),
            notation: FACTS.join("\n"),
            prior: "Length".into(),
            style: "One observation per line".into(),
            ..Default::default()
        }),
        materials: vec![Material {
            resource: Resource::Memo { id: "gauge".into() },
            version: "2".into(),
        }],
        ..Default::default()
    };
    let mut outline = Step::book_step(true, vec![]);
    outline.title = "Plan three connected sections".into();
    outline.output = p.artifact.clone();
    outline.criteria = "Introduce each prerequisite before use".into();
    p.steps.push(outline);
    p
}

fn run(planner: &str, writer: &str) -> Result<(Value, Metrics, Value)> {
    let mut p = fixture();
    let mut metrics = Metrics::default();
    let material = p.materials[0].clone();
    let mut search = Search::new(&p.steps[0], "Dawn Evening Rise");
    let collection = format!(
        "{}{}\n",
        "Unrelated shelf\n".repeat(10_000),
        FACTS.join("\n")
    );
    search.scan(1, &material, &collection, &[]);
    let sources = search.finish();
    ensure!(sources.len() == 3);
    p.steps[0].section.as_mut().unwrap().passages = sources.clone();
    let planner_input = p.book_brief(0)?;
    let mut inputs = vec![planner_input.clone()];
    // One script omits an introduction. Both writers get the resulting
    // approved plan, with identical source and call limits.
    let outline: Vec<_> = TITLES
        .iter()
        .enumerate()
        .map(|(i, title)| {
            let after: Vec<_> = (i != 0).then_some(i).into_iter().collect();
            let teaches = if planner == "Luna" && i == 1 {
                ""
            } else {
                ["Dawn", "Evening", "Rise"][i]
            };
            json!({
                "title":title, "after":after, "output":format!("Explain {title}"),
                "criteria":"Use the gauge record", "requires":(["Length","Dawn","Evening"][i]),
                "teaches":teaches
            })
        })
        .collect();
    let raw = serde_json::to_string(&outline)?;
    let mut steps = parse_steps(&raw, true)?;
    for step in &mut steps {
        step.section.as_mut().unwrap().passages = sources.clone();
    }
    metrics.record(&planner_input.to_string(), &raw)?;
    p.steps = steps;
    p.approve()?;
    let mut drafts = vec![];
    for i in 0..3 {
        ensure!(p.ready(&p.steps[i]));
        let input = p.book_brief(i)?;
        let fact = if writer == "Sol" && i == 2 {
            "Rise = 4 m"
        } else {
            FACTS[i]
        };
        let cite = if writer == "Luna" && i == 1 { 0 } else { i };
        let draft = format!("{} {}", fact, sources[cite].tag);
        metrics.record(&input.to_string(), &draft)?;
        inputs.push(input);
        p.save_draft(i, draft.clone(), sources.clone())?;
        metrics.assess(&p, i, &sources[i]);
        drafts.push(draft);
        p.submit(i, p.steps[i].proof().unwrap())?;
        p.review(
            i,
            "Synthetic checkpoint to exercise downstream context".into(),
            true,
        )?;
    }
    Ok((
        json!({"outline":outline,"drafts":drafts}),
        metrics,
        json!(inputs),
    ))
}

// Shuffle pairing order with a reproducible, operator-held seed. The reviewer
// sees the same rubric and approved material for all four anonymous candidates.
fn experiment(seed: &str, repairs: &BTreeMap<String, u64>) -> Result<(Value, Value)> {
    let mut pairs = [
        ("Sol", "Sol"),
        ("Sol", "Luna"),
        ("Luna", "Sol"),
        ("Luna", "Luna"),
    ];
    pairs.sort_by_key(|(p, w)| digest(&format!("textbook-v1/{seed}/{p}/{w}")));
    let mut public = BTreeMap::new();
    let mut private = BTreeMap::new();
    let mut shared = Value::Null;
    for (i, (planner, writer)) in pairs.into_iter().enumerate() {
        let id = format!("C{}", i + 1);
        let (candidate, mut metrics, inputs) = run(planner, writer)?;
        if shared.is_null() {
            shared = inputs[0].clone();
        }
        ensure!(shared == inputs[0] && inputs.as_array().unwrap().len() == 4);
        metrics.human_repair_seconds = repairs.get(&id).copied();
        public.insert(id.clone(), candidate);
        private.insert(
            id,
            json!({"planner":planner,"writer":writer,"metrics":metrics,"inputs":inputs}),
        );
    }
    ensure!(repairs.keys().all(|id| public.contains_key(id)));
    let blind = json!({"notice":NOTICE,"brief":shared,"candidates":public,
        "rubric":"Check each reading, cited line and edition. Check prerequisites and notation across chapters. Record actual repair seconds per candidate if available."});
    let key = json!({"notice":NOTICE,"seed":seed,"review_sha256":digest(&serde_json::to_string_pretty(&blind)?),"pairings":private,
        "budget":{"plans":1,"sections":3,"input_bytes_per_call":BUDGET_IN,"output_bytes_per_call":BUDGET_OUT,"synthetic_unit_weights":[1,2]}});
    Ok((blind, key))
}

#[test]
fn blinded_fixture() -> Result<()> {
    let (blind, key) = experiment("sample", &BTreeMap::new())?;
    ensure!((blind.clone(), key.clone()) == experiment("sample", &BTreeMap::new())?);
    ensure!(!["Sol", "Luna", "metrics", "cost_units", "seed"]
        .iter()
        .any(|word| blind.to_string().contains(word)));
    for item in key["pairings"].as_object().unwrap().values() {
        let m = &item["metrics"];
        ensure!(m["human_repair_seconds"].is_null());
        ensure!(m["factual_errors"] == usize::from(item["writer"] == "Sol"));
        ensure!(m["citation_errors"] == usize::from(item["writer"] == "Luna"));
        ensure!(m["sequencing_errors"] == usize::from(item["planner"] == "Luna"));
        ensure!(m["consistency_errors"] == if item["writer"] == "Sol" { 2 } else { 0 });
        ensure!(m["synthetic_cost_units"].as_u64().unwrap() > 0);
    }
    ensure!(Metrics::default()
        .record(&"a".repeat(BUDGET_IN + 1), "x")
        .is_err());
    ensure!(Metrics::default()
        .record("x", &"a".repeat(BUDGET_OUT + 1))
        .is_err());
    let repaired = experiment("sample", &BTreeMap::from([("C1".into(), 0)]))?;
    ensure!(
        repaired.0 == blind && repaired.1["pairings"]["C1"]["metrics"]["human_repair_seconds"] == 0
    );

    if let Some(dir) = std::env::var_os("FUZUKUE_TEXTBOOK_TRIAL") {
        let seed = std::env::var("FUZUKUE_TEXTBOOK_SEED")?;
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Repairs {
            review_sha256: String,
            seconds: BTreeMap<String, u64>,
        }
        let (blind, key) = if let Some(path) = std::env::var_os("FUZUKUE_TEXTBOOK_REPAIRS") {
            let log: Repairs = serde_json::from_slice(&fs::read(path)?)?;
            let pair = experiment(&seed, &log.seconds)?;
            ensure!(
                pair.1["review_sha256"] == log.review_sha256,
                "Repair log for another review"
            );
            pair
        } else {
            experiment(&seed, &BTreeMap::new())?
        };
        let root = Path::new(&dir);
        fs::create_dir_all(root)?;
        for (name, data) in [("review.json", blind), ("operator.json", key)] {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(root.join(name))?;
            file.write_all(&serde_json::to_vec_pretty(&data)?)?;
        }
    }
    Ok(())
}
