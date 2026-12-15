// Frozen synthetic k1/k3 records shared by the reader and headless tests.
// A tojihimo v3 import for chapter.tex and a two-sided group, both at schema 1.
fn install_citation_store(root: &std::path::Path) -> std::io::Result<()> {
    use sha2::{Digest, Sha256};
    for object in [
        "k1\tb\n{\"format_version\":3,\"units\":[{\"id\":\"p-000000000001\",\"kind\":\"paragraph\",\"fragments\":[{\"source_path\":\"chapter.tex\",\"text\":\"We follow \\\\citet{cepeda2006} for the spacing schedule.\"}],\"content_hash\":\"sha256:9f6af0ae233ba7823a01380bfd689e19da60b4bc340b524ffd2cbcd114e0bac1\"}],\"retired\":[],\"merged_into\":{}}",
        "k1\tb\n{\"format_version\":3,\"base\":\"sha256:e2ad8a24b27f68b1fd26cb5b6ec0539f5f3f9e4f650050e72ccd5daa9d911482\",\"target_order\":[\"p-000000000001\"],\"entries\":{}}",
        "k1\tb\n{\"map\":\"7427cbc182abcb2d34ffbb49f69ebeaa1546a9ee66e96980a23472ed934b89cb\",\"patch\":\"05c243ab0152b1445393204c01d7d579cf123b08ea96aea0aa06694e138f98c1\"}",
        "k3\td\ti\nb\t05c243ab0152b1445393204c01d7d579cf123b08ea96aea0aa06694e138f98c1\nb\t7427cbc182abcb2d34ffbb49f69ebeaa1546a9ee66e96980a23472ed934b89cb\nb\taa1f934f5dbd2531832fc1fcba0ed7b8712a57804bf528a29b8dbe12603adabf\nf\tpayload\taa1f934f5dbd2531832fc1fcba0ed7b8712a57804bf528a29b8dbe12603adabf\nf\tschema\t1\n",
        "k3\te\tu\no\timport.paper\nt\tmigration/tojihimo/paper\nb\t461846461f61e3c0c3d658adf22b05e955c5199182d2a1c9b74e458285af6d0c\n",
        "k1\tb\n{\"group_id\":\"spacing\",\"retired\":false,\"sides\":{\"en\":{\"artifact\":\"paper\",\"kind\":\"tex\",\"language\":\"en\",\"members\":{\"paper\":{\"ordinal\":null,\"role\":\"manuscript\",\"scope\":\"tex-source\",\"unit\":{\"artifact\":\"paper\",\"unit\":\"p-000000000001\"}}}},\"ja\":{\"artifact\":\"translation\",\"kind\":\"tex\",\"language\":\"ja\",\"members\":{\"translation\":{\"ordinal\":null,\"role\":\"manuscript\",\"scope\":\"tex-source\",\"unit\":{\"artifact\":\"translation\",\"unit\":\"p-000000000002\"}}}}}}",
        "k3\td\tg\nb\te83bd85fa541b5ee774d7b997f605085399504df2780c109b07a02fea7e08271\nf\tpayload\te83bd85fa541b5ee774d7b997f605085399504df2780c109b07a02fea7e08271\nf\tschema\t1\n",
        "k3\te\tu\no\tadd.spacing\nt\tgroup/spacing\nb\t500dabe1d318ec1c53487cb3995024b94f50a363ff5124b98af6d4af4e4a6463\n",
    ] {
        let id = format!("{:x}", Sha256::digest(object.as_bytes()));
        let version = if object.starts_with("k1") { "v1" } else { "v3" };
        let shard = root.join(".kyogo/objects").join(version).join(&id[..2]);
        std::fs::create_dir_all(&shard)?;
        std::fs::write(shard.join(format!("{}.kyo", &id[2..])), object)?;
    }
    Ok(())
}
