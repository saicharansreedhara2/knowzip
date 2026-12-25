use knowzip_retrieval::{route, QueryKind::*};

#[test]
fn routes_representative_queries() {
    let cases = [
        // exact lookups: identifiers and quoted phrases, no LLM needed
        ("max_attempts", ExactLookup, false),
        ("requests_per_minute", ExactLookup, false),
        ("\"notice period\"", ExactLookup, false),
        ("ERR_504 timeout", ExactLookup, false),
        ("api.gateway.cert", ExactLookup, false),
        // keywords
        ("quokka island", Keyword, false),
        ("laptop refresh policy", Keyword, false),
        // numerical
        ("How many days of annual leave do I get?", Numerical, true),
        ("What is the total budget for Project Tern?", Numerical, true),
        ("When does the contract renew?", Numerical, true),
        ("how heavy is the Falcon X7", Numerical, true),
        // comparison
        ("Compare the Aurora and the Borealis battery life", Comparison, true),
        ("What is the difference between sick pay and parental leave?", Comparison, true),
        ("Kestrel vs Lumen warranty", Comparison, true),
        // summary
        ("Summarize the incident report", Summary, true),
        ("Give me the key points of the roadmap", Summary, true),
        // entity relationship
        ("Who is responsible for the certificate fix?", EntityRelationship, true),
        ("Who is in charge of Project Heron?", EntityRelationship, true),
        // multi-document
        ("Which documents mention the data centre migration?", MultiDocument, true),
        ("List all projects across all files", MultiDocument, true),
        // semantic
        ("Why did the outage happen?", Semantic, true),
        ("Explain how remote work is handled", Semantic, true),
        ("What does churn mean?", Semantic, true),
    ];
    let mut wrong = vec![];
    for (q, kind, llm) in cases {
        let p = route(q);
        if p.kind != kind || p.use_llm != llm {
            wrong.push(format!("{q:?}: got {:?}/llm={} want {:?}/llm={}", p.kind, p.use_llm, kind, llm));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn plans_scale_with_query_kind() {
    let sem = route("Why did the outage happen?");
    let sum = route("Summarize the incident report");
    assert!(sum.top_k > sem.top_k && sum.max_sources > sem.max_sources);
    let exact = route("max_attempts");
    assert!(exact.weights.lexical > exact.weights.vector);
    let _ = route(""); // empty query must not panic
    assert_eq!(route("   ").kind, Keyword);
}
