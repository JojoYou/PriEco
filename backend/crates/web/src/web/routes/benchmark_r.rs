use prieco_benchmark::eval;
use prieco_core::colors;
use rocket::get;

#[get("/benchmark")]
pub async fn benchmark_r() -> String {
    match eval::run() {
        Ok(ev) => {
            let mut out = String::with_capacity(ev.len());
            for item in ev {
                out.push_str(&format!("{}: <br>", item.0));
            }
            out
        }
        Err(e) => {
            eprintln!("{}Failed /benchmark!{} {}", colors::RED, colors::RESET, e);
            "Failed to load: Server error!".to_string()
        }
    }
}
