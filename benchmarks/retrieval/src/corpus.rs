//! Deterministic evaluation corpus: fictional documents in many formats and
//! questions with known answers. A retrieval hit means a returned chunk comes
//! from the right file and contains both the `answer` and (if set) the
//! `anchor` string, so the metric does not depend on chunk boundaries.

use std::{fs, io, path::Path};

use crate::writers::{self, Block};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Short keyword-style query that reuses document wording.
    Keyword,
    /// Natural-language question phrased differently from the document.
    Paraphrase,
    /// Asks for a number, date or other exact value.
    Numeric,
    /// Question language differs from the document language.
    CrossLingual,
    /// No document contains the answer.
    Unanswerable,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Keyword => "keyword",
            Kind::Paraphrase => "paraphrase",
            Kind::Numeric => "numeric",
            Kind::CrossLingual => "cross-lingual",
            Kind::Unanswerable => "unanswerable",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Question {
    pub id: usize,
    pub kind: Kind,
    pub text: String,
    pub file: Option<String>,
    pub answer: Option<String>,
    pub anchor: Option<String>,
}

#[derive(Default)]
struct Qs(Vec<Question>);

impl Qs {
    fn add(&mut self, kind: Kind, text: impl Into<String>, file: &str, answer: impl Into<String>, anchor: Option<&str>) {
        let id = self.0.len() + 1;
        self.0.push(Question {
            id,
            kind,
            text: text.into(),
            file: Some(file.into()),
            answer: Some(answer.into()),
            anchor: anchor.map(Into::into),
        });
    }
    fn none(&mut self, text: &str) {
        let id = self.0.len() + 1;
        self.0.push(Question { id, kind: Kind::Unanswerable, text: text.into(), file: None, answer: None, anchor: None });
    }
}

fn put(dir: &Path, name: &str, data: impl AsRef<[u8]>) -> io::Result<()> {
    let p = dir.join(name);
    fs::create_dir_all(p.parent().unwrap())?;
    fs::write(p, data)
}

pub fn generate(dir: &Path, distractors: usize) -> io::Result<Vec<Question>> {
    let mut q = Qs::default();
    products(dir, &mut q)?;
    hr_policy(dir, &mut q)?;
    sales(dir, &mut q)?;
    customers(dir, &mut q)?;
    roadmap(dir, &mut q)?;
    incident(dir, &mut q)?;
    api_config(dir, &mut q)?;
    faq(dir, &mut q)?;
    meeting(dir, &mut q)?;
    glossary(dir, &mut q)?;
    spanish(dir, &mut q)?;
    distractor_docs(dir, distractors)?;
    for t in [
        "What is the chief executive's favourite colour?",
        "How many moons does Neptune have?",
        "Which airline does the company use for transatlantic flights?",
        "What was the revenue of the Antarctic region?",
        "Who won the football match last Sunday?",
        "What is the recipe for the cafeteria's tomato soup?",
    ] {
        q.none(t);
    }
    Ok(q.0)
}

// ---- products.md (Markdown) -------------------------------------------------
fn products(dir: &Path, q: &mut Qs) -> io::Result<()> {
    let names = ["Aurora", "Borealis", "Cobalt", "Dynamo", "Ember", "Falcon", "Glacier", "Harbor", "Ion", "Juniper", "Kestrel", "Lumen"];
    let mut md = String::from("# Product Handbook\n\nField devices sold by Zephyr Dynamics.\n\n");
    for (i, n) in names.iter().enumerate() {
        let name = format!("{n} X{}", i + 1);
        let (hours, kg10, warranty) = (8 + (i * 7) % 23, 10 + (i * 3) % 9, 12 + 6 * (i % 4));
        let kg = format!("{}.{} kg", kg10 / 10, kg10 % 10);
        md.push_str(&format!("## {name}\n\nThe {name} is a rugged handheld unit. It weighs {kg} and runs for {hours} hours on one charge. Warranty: {warranty} months.\n\n"));
        match i % 3 {
            0 => q.add(Kind::Paraphrase, format!("How long can the {name} operate before it needs charging?"), "products.md", format!("{hours} hours"), Some(&name)),
            1 => q.add(Kind::Numeric, format!("How heavy is the {name}?"), "products.md", kg, Some(&name)),
            _ => q.add(Kind::Keyword, format!("{name} warranty months"), "products.md", format!("{warranty} months"), Some(&name)),
        }
    }
    put(dir, "products.md", md)
}

// ---- hr-policy.docx (DOCX, with cross-lingual questions) --------------------
fn hr_policy(dir: &Path, q: &mut Qs) -> io::Result<()> {
    let b = |l, t: &str| Block::Heading(l, t.into());
    let p = |t: &str| Block::Para(t.into());
    let blocks = vec![
        b(1, "People Policy"),
        b(2, "Time away"),
        p("Full-time staff receive 27 days of annual leave."),
        p("New parents may take 16 weeks of parental leave."),
        p("Illness is covered by full sick pay for up to 10 days."),
        b(2, "Remote work"),
        p("Employees may work remotely up to 3 days per week."),
        p("A one-time home-office stipend of 450 dollars is paid on request."),
        b(2, "Expenses"),
        p("Meals while travelling are reimbursed at 55 dollars per day."),
        p("Economy class is required for flights shorter than 6 hours."),
        b(2, "Employment terms"),
        p("The standard notice period is 60 days."),
        p("Passwords must be rotated every 90 days."),
        p("Laptops are refreshed every 36 months."),
        Block::Row(vec!["Level".into(), "Bonus".into()]),
        Block::Row(vec!["Senior".into(), "12 percent".into()]),
        Block::Row(vec!["Principal".into(), "18 percent".into()]),
    ];
    put(dir, "hr-policy.docx", writers::docx(&blocks))?;
    let f = "hr-policy.docx";
    q.add(Kind::Paraphrase, "How many weeks off do new parents get?", f, "16 weeks", None);
    q.add(Kind::Paraphrase, "How much money can I claim for setting up a desk at home?", f, "450 dollars", None);
    q.add(Kind::Numeric, "How long must I give before resigning?", f, "60 days", None);
    q.add(Kind::Paraphrase, "How often do I have to change my login secret?", f, "90 days", None);
    q.add(Kind::Keyword, "laptop refresh months", f, "36 months", None);
    q.add(Kind::Paraphrase, "What are the daily food allowances on business trips?", f, "55 dollars", None);
    q.add(Kind::Numeric, "What bonus does a Principal receive?", f, "18 percent", Some("Principal"));
    q.add(Kind::Paraphrase, "When am I required to book the cheapest seat on a plane?", f, "6 hours", None);
    q.add(Kind::CrossLingual, "Wie viele Tage Urlaub gibt es pro Jahr?", f, "27 days", None);
    q.add(Kind::CrossLingual, "Combien de semaines de congé parental ?", f, "16 weeks", None);
    q.add(Kind::CrossLingual, "¿Cuántos días de trabajo remoto se permiten por semana?", f, "3 days", None);
    q.add(Kind::CrossLingual, "Quanti giorni di malattia sono pagati per intero?", f, "10 days", None);
    Ok(())
}

// ---- sales-2025.xlsx (XLSX) --------------------------------------------------
fn sales(dir: &Path, q: &mut Qs) -> io::Result<()> {
    let regions = ["Nordics", "Iberia", "DACH", "Benelux", "Baltics", "Alps", "Balkans", "Maghreb"];
    let mut rows = vec![vec!["Region".to_string(), "Q1".into(), "Q2".into(), "Q3".into(), "Q4".into()]];
    let mut val = vec![];
    for (r, name) in regions.iter().enumerate() {
        let v: Vec<u32> = (0..4).map(|c| 100_000 + ((r as u32 * 37 + c * 91 + 13) % 50) * 3_000).collect();
        rows.push(std::iter::once(name.to_string()).chain(v.iter().map(|x| x.to_string())).collect());
        val.push(v);
    }
    put(dir, "sales-2025.xlsx", writers::xlsx("Revenue 2025", &rows))?;
    let qn = ["first", "second", "third", "fourth"];
    for (r, name) in regions.iter().enumerate() {
        let c = (r * 3) % 4;
        let v = val[r][c].to_string();
        if r % 2 == 0 {
            q.add(Kind::Numeric, format!("What did {name} bring in during the {} quarter?", qn[c]), "sales-2025.xlsx", v, Some(name));
        } else {
            q.add(Kind::Keyword, format!("{name} Q{} revenue", c + 1), "sales-2025.xlsx", v, Some(name));
        }
    }
    Ok(())
}

// ---- customers.csv (CSV) -----------------------------------------------------
fn customers(dir: &Path, q: &mut Qs) -> io::Result<()> {
    let adj = ["Harbor", "Quill", "Bramble", "Tidewater", "Ironbark", "Saffron", "Copperleaf", "Starling"];
    let noun = ["Analytics", "Logistics", "Foods", "Capital", "Media"];
    let cities = ["Lisbon", "Oslo", "Porto", "Bergen", "Graz", "Ghent", "Riga", "Tartu", "Split", "Brno", "Gdansk", "Turku", "Aarhus", "Malmo", "Cork", "Leiden", "Basel", "Lugano", "Bilbao", "Seville", "Valencia", "Nantes", "Lille", "Rennes", "Bremen", "Leipzig", "Dresden", "Essen", "Parma", "Verona", "Turin", "Siena", "Patras", "Ioannina", "Plovdiv", "Varna", "Kosice", "Zilina", "Maribor", "Celje"];
    let months = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let mut csv = String::from("company,city,contract_value,renewal_month\n");
    let mut rows = vec![];
    for i in 0..40 {
        let name = format!("{} {}", adj[i / 5], noun[i % 5]);
        let (city, value, month) = (cities[i], 20_000 + (i * 7919 % 90) * 1000, months[(i * 5) % 12]);
        csv.push_str(&format!("{name},{city},{value},{month}\n"));
        rows.push((name, city, value, month));
    }
    put(dir, "customers.csv", csv)?;
    for (k, i) in [3usize, 7, 11, 14, 18, 22, 25, 29, 31, 34, 37, 39].iter().enumerate() {
        let (name, city, value, month) = &rows[*i];
        match k % 3 {
            0 => q.add(Kind::Paraphrase, format!("In which town is {name} based?"), "customers.csv", *city, Some(name)),
            1 => q.add(Kind::Numeric, format!("How much is the contract with {name} worth?"), "customers.csv", value.to_string(), Some(name)),
            _ => q.add(Kind::Paraphrase, format!("When does the agreement with {name} need to be renewed?"), "customers.csv", *month, Some(name)),
        }
    }
    Ok(())
}

// ---- roadmap.pptx (PPTX) -----------------------------------------------------
fn roadmap(dir: &Path, q: &mut Qs) -> io::Result<()> {
    let projects = [("Tern", "Priya Raman", "14 March 2026", "2.4 million dollars"), ("Osprey", "Jonas Berg", "2 June 2026", "910 thousand dollars"), ("Heron", "Amara Okafor", "19 September 2026", "5.1 million dollars"), ("Plover", "Diego Alvarez", "30 November 2026", "1.7 million dollars"), ("Curlew", "Mei Tanaka", "8 January 2027", "3.3 million dollars")];
    let slides: Vec<(String, Vec<String>)> = projects
        .iter()
        .map(|(n, o, d, b)| (format!("Project {n}"), vec![format!("Owner: {o}"), format!("Launch date: {d}"), format!("Budget: {b}")]))
        .collect();
    put(dir, "roadmap.pptx", writers::pptx(&slides))?;
    for (i, (n, o, d, b)) in projects.iter().enumerate() {
        let anchor = format!("Project {n}");
        q.add(Kind::Paraphrase, format!("Who is in charge of {anchor}?"), "roadmap.pptx", *o, Some(&anchor));
        if i % 2 == 0 {
            q.add(Kind::Numeric, format!("When does {anchor} go live?"), "roadmap.pptx", *d, Some(&anchor));
        } else {
            q.add(Kind::Numeric, format!("How much money is set aside for {anchor}?"), "roadmap.pptx", *b, Some(&anchor));
        }
    }
    Ok(())
}

// ---- incident-report.pdf (PDF, 3 pages) --------------------------------------
fn incident(dir: &Path, q: &mut Qs) -> io::Result<()> {
    let l = |s: &str| s.to_string();
    let pages = vec![
        vec![l("Incident Report 2025-02: Payment gateway outage"), l("On 9 February 2025 the payment gateway was unavailable for 47 minutes."), l("About 12400 checkout attempts failed during the window."), l("Customers were notified through the status page at 14:20 UTC.")],
        vec![l("Root cause analysis"), l("An automated renewal job failed to replace the expired TLS certificate."), l("The monitoring alert was routed to a retired on-call rotation."), l("Detection took 22 minutes because of the misrouted alert.")],
        vec![l("Follow-up actions"), l("Marta Kowalski owns the certificate automation fix."), l("The fix must be completed by 28 February 2025."), l("A quarterly drill of the on-call rotation will be introduced.")],
    ];
    put(dir, "incident-report.pdf", writers::pdf(&pages))?;
    let f = "incident-report.pdf";
    q.add(Kind::Numeric, "How long was the payments service down?", f, "47 minutes", None);
    q.add(Kind::Numeric, "How many purchases did not go through?", f, "12400", None);
    q.add(Kind::Paraphrase, "Why did the outage happen?", f, "expired TLS certificate", None);
    q.add(Kind::Paraphrase, "Why was the problem noticed so late?", f, "misrouted alert", None);
    q.add(Kind::Paraphrase, "Who is responsible for preventing a repeat?", f, "Marta Kowalski", None);
    q.add(Kind::Numeric, "What is the deadline for the remediation?", f, "28 February 2025", None);
    q.add(Kind::Keyword, "status page notification time", f, "14:20 UTC", None);
    q.add(Kind::CrossLingual, "¿Cuánto tardó en detectarse la incidencia?", f, "22 minutes", None);
    Ok(())
}

// ---- api-config.json (JSON) --------------------------------------------------
fn api_config(dir: &Path, q: &mut Qs) -> io::Result<()> {
    let json = r#"{"service":{"name":"orders-api","rate_limit":{"requests_per_minute":600,"burst":120},"timeouts":{"connect_ms":2500,"read_ms":15000},"retries":{"max_attempts":5,"backoff_ms":400}},"storage":{"bucket":"zd-orders-eu","retention_days":365,"encryption":"aes-256"},"features":{"beta_checkout":false,"max_cart_items":75}}"#;
    put(dir, "api-config.json", json)?;
    let f = "api-config.json";
    q.add(Kind::Paraphrase, "How many calls per minute are allowed?", f, "requests_per_minute: 600", None);
    q.add(Kind::Paraphrase, "How long do we wait to establish a connection?", f, "connect_ms: 2500", None);
    q.add(Kind::Numeric, "How many times is a failed request retried?", f, "max_attempts: 5", None);
    q.add(Kind::Keyword, "storage retention_days", f, "retention_days: 365", None);
    q.add(Kind::Paraphrase, "Which cipher protects stored orders?", f, "encryption: aes-256", None);
    q.add(Kind::Paraphrase, "What is the maximum number of items in a basket?", f, "max_cart_items: 75", None);
    q.add(Kind::Keyword, "bucket name", f, "bucket: zd-orders-eu", None);
    q.add(Kind::Numeric, "How long can the server take to respond before giving up?", f, "read_ms: 15000", None);
    Ok(())
}

// ---- faq.html (HTML) ---------------------------------------------------------
fn faq(dir: &Path, q: &mut Qs) -> io::Result<()> {
    let items = [
        ("How do I replace a lost access badge?", "Visit the security desk on floor 2 with photo identification."),
        ("Where can I park my bicycle?", "Covered racks are located behind building C near the east entrance."),
        ("What time does the cafeteria close?", "The cafeteria closes at 15:30 on weekdays."),
        ("How do I book a meeting room?", "Use the Rooms tab in the intranet calendar and select a free slot."),
        ("Who do I call about a broken monitor?", "Call the IT helpdesk on extension 4417."),
        ("Is there a quiet space for focused work?", "The library on floor 5 is reserved for silent work."),
        ("How can I request a standing desk?", "Submit the ergonomics form to facilities and attach a manager approval."),
        ("When is the building open on weekends?", "Weekend access requires a pre-registered visitor pass until 18:00."),
    ];
    let mut h = String::from("<html><head><title>Office FAQ</title><style>p{}</style></head><body><nav><a href='/'>Home</a><a href='/hr'>HR</a></nav><h1>Office FAQ</h1>");
    for (qq, a) in items {
        h.push_str(&format!("<h2>{qq}</h2><p>{a}</p>"));
    }
    h.push_str("<footer>Copyright Zephyr Dynamics</footer></body></html>");
    put(dir, "faq.html", h)?;
    let f = "faq.html";
    q.add(Kind::Paraphrase, "My building pass is gone, what should I do?", f, "security desk on floor 2", None);
    q.add(Kind::Paraphrase, "Where do I leave my bike?", f, "behind building C", None);
    q.add(Kind::Numeric, "Until what hour can I get lunch?", f, "15:30", None);
    q.add(Kind::Paraphrase, "How can I reserve a conference space?", f, "Rooms tab", None);
    q.add(Kind::Numeric, "What number do I dial for monitor problems?", f, "4417", None);
    q.add(Kind::Paraphrase, "Where can I work in silence?", f, "library on floor 5", None);
    q.add(Kind::Paraphrase, "What do I need to get an adjustable-height table?", f, "manager approval", None);
    q.add(Kind::CrossLingual, "Wann ist das Gebäude am Wochenende geöffnet?", f, "18:00", None);
    Ok(())
}

// ---- meeting-2025-03.txt (plain text) ------------------------------------------
fn meeting(dir: &Path, q: &mut Qs) -> io::Result<()> {
    let t = "Steering committee, 12 March 2025\n\nAttendees: Priya, Jonas, Amara, Diego.\n\nDecisions\n- The data centre migration moves to the week of 21 April.\n- The marketing budget for the second half is capped at 380000 dollars.\n- Vendor Lumina Cloud is selected as the new hosting provider.\n\nAction items\n- Jonas drafts the migration runbook by 28 March.\n- Amara negotiates the hosting contract with a target discount of 15 percent.\n- Diego books the offsite for the first week of June in Lisbon.\n\nRisks\n- Staff shortages in the network team may delay cutover.\n- The legacy billing system cannot run in the new region before patch 7.2.\n";
    put(dir, "meeting-2025-03.txt", t)?;
    let f = "meeting-2025-03.txt";
    q.add(Kind::Paraphrase, "When will the servers be relocated?", f, "week of 21 April", None);
    q.add(Kind::Numeric, "What is the spending ceiling for promotion in the latter half of the year?", f, "380000 dollars", None);
    q.add(Kind::Paraphrase, "Which company will host our systems?", f, "Lumina Cloud", None);
    q.add(Kind::Paraphrase, "Who is writing the runbook?", f, "Jonas drafts the migration runbook", None);
    q.add(Kind::Numeric, "What price reduction is Amara aiming for?", f, "15 percent", None);
    q.add(Kind::Keyword, "offsite June Lisbon", f, "offsite for the first week of June in Lisbon", None);
    q.add(Kind::Paraphrase, "What could slow down the cutover?", f, "Staff shortages", None);
    q.add(Kind::Keyword, "legacy billing patch", f, "patch 7.2", None);
    Ok(())
}

// ---- glossary.xml (XML) --------------------------------------------------------
fn glossary(dir: &Path, q: &mut Qs) -> io::Result<()> {
    let terms = [
        ("Churn", "The percentage of customers who stop paying in a given period."),
        ("Backlog", "An ordered list of work items waiting to be scheduled."),
        ("Idempotent", "An operation that gives the same result when repeated."),
        ("Runway", "The number of months a company can operate with its current cash."),
        ("Latency", "The delay between a request and the start of the response."),
        ("Cohort", "A group of users who share a common starting month."),
    ];
    let mut x = String::from("<?xml version=\"1.0\"?><glossary>");
    for (t, d) in terms {
        x.push_str(&format!("<entry term=\"{t}\"><definition>{d}</definition></entry>"));
    }
    x.push_str("</glossary>");
    put(dir, "glossary.xml", x)?;
    let f = "glossary.xml";
    q.add(Kind::Paraphrase, "What does it mean when users cancel their subscriptions?", f, "stop paying", Some("Churn"));
    q.add(Kind::Paraphrase, "What is a list of pending tasks called?", f, "waiting to be scheduled", Some("Backlog"));
    q.add(Kind::Keyword, "idempotent definition", f, "same result when repeated", Some("Idempotent"));
    q.add(Kind::Paraphrase, "How many months can we survive on the money we have?", f, "current cash", Some("Runway"));
    q.add(Kind::Keyword, "latency meaning", f, "delay between a request", Some("Latency"));
    q.add(Kind::Paraphrase, "What do you call people who joined in the same month?", f, "common starting month", Some("Cohort"));
    Ok(())
}

// ---- politica-viajes.txt (Spanish document, English questions) -----------------
fn spanish(dir: &Path, q: &mut Qs) -> io::Result<()> {
    let t = "Política de viajes y vacaciones\n\nLos empleados tienen derecho a 22 días de vacaciones al año.\n\nLos gastos de hotel se reembolsan hasta 140 euros por noche.\n\nLos viajes en tren son obligatorios para trayectos de menos de 4 horas.\n\nLa solicitud de viaje debe presentarse con 15 días de antelación.\n\nEl uso del coche particular se paga a 0,30 euros por kilómetro.\n\nLos recibos deben entregarse en un plazo de 10 días tras el regreso.\n\nEl seguro de viaje cubre hasta 50000 euros en gastos médicos.\n\nLas reuniones con clientes en el extranjero requieren aprobación del director.\n";
    put(dir, "politica-viajes.txt", t)?;
    let f = "politica-viajes.txt";
    q.add(Kind::CrossLingual, "How many vacation days do employees get per year?", f, "22 días", None);
    q.add(Kind::CrossLingual, "What is the maximum hotel reimbursement per night?", f, "140 euros", None);
    q.add(Kind::CrossLingual, "When is travelling by train mandatory?", f, "menos de 4 horas", None);
    q.add(Kind::CrossLingual, "How far in advance must a trip request be submitted?", f, "15 días de antelación", None);
    q.add(Kind::CrossLingual, "How much is paid per kilometre for a private car?", f, "0,30 euros", None);
    q.add(Kind::CrossLingual, "How soon after returning must receipts be handed in?", f, "10 días", None);
    q.add(Kind::CrossLingual, "What is the medical coverage limit of the travel insurance?", f, "50000 euros", None);
    q.add(Kind::CrossLingual, "Who has to approve meetings with foreign clients?", f, "aprobación del director", None);
    Ok(())
}

// ---- distractors ---------------------------------------------------------------
/// Confusable filler: near-duplicates of the real documents' shapes (similar
/// product names, companies, policies, projects) with different values, so
/// retrieval has to discriminate, as it would in a real, crowded archive.
fn distractor_docs(dir: &Path, n: usize) -> io::Result<()> {
    let mut seed = 0x2545F4914F6CDD1Du64;
    let mut next = move |m: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % m as u64) as usize
    };
    let prod = ["Aurora", "Borealis", "Cobalt", "Dynamo", "Ember", "Falcon", "Glacier", "Harbor", "Ion", "Juniper", "Kestrel", "Lumen", "Meridian", "Nimbus"];
    let adj = ["Harbor", "Quill", "Bramble", "Tidewater", "Ironbark", "Saffron", "Copperleaf", "Starling", "Fernhill", "Goldcrest"];
    let noun = ["Analytics", "Logistics", "Foods", "Capital", "Media", "Energy", "Health"];
    let city = ["Lisbon", "Oslo", "Porto", "Bergen", "Graz", "Ghent", "Riga", "Tartu", "Split", "Brno", "Gdansk", "Turku", "Kiel", "Ulm", "Trier"];
    let month = ["January", "March", "May", "July", "September", "November"];
    let person = ["Priya Raman", "Jonas Berg", "Amara Okafor", "Diego Alvarez", "Mei Tanaka", "Lena Fischer", "Omar Haddad", "Sara Lindqvist"];
    let animal = ["Tern", "Osprey", "Heron", "Plover", "Curlew", "Swift", "Lark", "Wren", "Kite"];
    for i in 0..n {
        let mut t = String::new();
        t.push_str(&format!("# Archive note {i}\n\n"));
        for _ in 0..4 {
            match next(4) {
                0 => {
                    let name = format!("{} {}{}", prod[next(prod.len())], ["Y", "Z", "V"][next(3)], 1 + next(40));
                    t.push_str(&format!("The {name} is a bench unit. It weighs {}.{} kg and runs for {} hours on one charge. Warranty: {} months.\n\n", 1 + next(5), next(10), 6 + next(30), 6 + 6 * next(8)));
                }
                1 => t.push_str(&format!(
                    "{} {} is based in {} and its agreement of {} dollars is renewed every {}.\n\n",
                    adj[next(adj.len())], noun[next(noun.len())], city[next(city.len())], 15_000 + 1000 * next(95), month[next(month.len())]
                )),
                2 => t.push_str(&format!(
                    "Project {} is led by {} and is planned for {} {} 20{} with a budget of {}.{} million dollars.\n\n",
                    animal[next(animal.len())], person[next(person.len())], 1 + next(28), month[next(month.len())], 26 + next(3), 1 + next(6), next(10)
                )),
                _ => t.push_str(&format!(
                    "Regional policy {}: staff receive {} days of leave, remote work is allowed {} days per week, and the notice period is {} days.\n\n",
                    i, 20 + next(10), 1 + next(4), 30 + 15 * next(4)
                )),
            }
        }
        put(dir, &format!("archive/note-{i:04}.md"), t)?;
    }
    Ok(())
}
