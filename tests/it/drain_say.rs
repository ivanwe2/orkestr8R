//! A drained server is named where people look, so nobody forgets it, and nobody asks it anything.

use orkestr8r::drain;
use serde_json::json;

use crate::drain_start::{drain_box, ork, result, two_servers};
use crate::support::fake_server::Script;

#[tokio::test(flavor = "multi_thread")]
async fn status_doctor_models_and_route_name_it() {
    let (ws, servers) = two_servers(Script::new(), Script::new()).await;
    let nothing = result(&ws, &["status"]).await;
    assert_eq!(nothing["data"]["drained"], json!([]));

    drain_box(&ws, &servers);

    let status = result(&ws, &["status"]).await;
    assert_eq!(status["data"]["drained"], json!(["box"]));
    let doctor = result(&ws, &["doctor"]).await;
    let checks = doctor["data"]["checks"].as_array().unwrap();
    for name in ["server", "tool_calling"] {
        let check = checks.iter().find(|c| c["name"] == name).unwrap();
        assert_eq!(check["ok"], true, "{check}");
        assert!(check["detail"].as_str().unwrap().contains("box is drained"));
    }
    let models = result(&ws, &["models", "--test"]).await;
    let of = |name: &str| {
        let all = models["data"]["servers"].as_array().unwrap();
        all.iter().find(|s| s["name"] == name).unwrap()["drained"].clone()
    };
    assert_eq!((of("box"), of("other")), (json!(true), json!(false)));
    let route = result(&ws, &["route"]).await;
    assert_eq!(route["data"]["pick"], "b", "{route:#}");
    for args in [["status"], ["models"], ["route"]] {
        let out = ork(&ws, &args).await;
        assert!(out.stdout.contains("drained"), "{args:?}: {}", out.stdout);
    }
    assert!(servers[0].requests().is_empty(), "nobody asked it");

    let url = servers[0].base_url();
    drain::set_drained(&ws.dir().join("state"), &url, false).unwrap();
    let route = result(&ws, &["route"]).await;
    assert_eq!(route["data"]["pick"], "grunt", "{route:#}");
}
