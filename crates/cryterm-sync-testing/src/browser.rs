use reqwest::{Client, Url, header::LOCATION, redirect::Policy};

/// Opens an address like a browser: follows all redirects and returns the
/// address where they end, even if nothing answers there.
pub async fn browse(url: &str) -> String {
    let client = Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .build()
        .expect("a client");
    let mut url = Url::parse(url).expect("a valid address");
    for _ in 0..10 {
        let Ok(response) = client.get(url.clone()).send().await else {
            return url.into();
        };
        let Some(location) = response.headers().get(LOCATION) else {
            return url.into();
        };
        let location = location.to_str().expect("an address in ASCII");
        url = url.join(location).expect("a valid address");
    }
    panic!("the redirects do not end");
}
