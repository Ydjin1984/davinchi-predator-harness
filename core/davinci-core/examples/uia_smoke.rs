use serde_json::json;

#[tokio::main]
async fn main() {
    let title = "DaVinchi Predator Harness";
    let sel = json!({"title": title, "control_type": "edit", "limit": 3});
    match davinci_core::windows::ui_find(sel.clone()).await {
        Ok(v) => println!("edits: {}", serde_json::to_string(&v["items"]).unwrap_or_default()),
        Err(e) => println!("find edits error: {e}"),
    }
    let t = davinci_core::windows::ui_type(json!({
        "title": title, "control_type": "edit", "text": "uia-smoke", "text_sendkeys": "uia-smoke", "limit": 1
    })).await;
    println!("type: {:?}", t.map(|v| v["method"].clone()));
    let r = davinci_core::windows::ui_read(json!({"title": title, "control_type": "edit", "limit": 1})).await;
    println!("read after type: {:?}", r.map(|v| v["text"].clone()));
    let c = davinci_core::windows::ui_type(json!({
        "title": title, "control_type": "edit", "text": "", "text_sendkeys": "", "limit": 1
    })).await;
    println!("clear: {:?}", c.map(|v| v["method"].clone()));
}
