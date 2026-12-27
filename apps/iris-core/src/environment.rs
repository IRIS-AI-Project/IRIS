use reqwest::{Client, Url};
use serde_json::{Value, json};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, PartialEq)]
pub enum Intent {
    Weather { city: Option<String> },
    Search { query: String, news: bool },
}

#[derive(Default)]
pub struct Environment {
    client: std::sync::OnceLock<Client>,
    weather_cache: Mutex<Option<(String, Instant, Value)>>,
    budget_path: Option<std::path::PathBuf>,
}

fn clean(s: &str, max: usize) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}
fn sensitive(s: &str) -> bool {
    let l = s.to_lowercase();
    [
        "пароль",
        "секрет",
        "токен",
        "api key",
        "password",
        "secret",
        "sk-",
        "@",
    ]
    .iter()
    .any(|w| l.contains(w))
}
fn search_declined(lower: &str) -> bool {
    [
        "не ищи",
        "не ищите",
        "не надо гуглить",
        "не нужно искать",
        "не надо искать",
        "не гугли",
        "не используй интернет",
        "не используй поиск",
        "не выходи в интернет",
        "не обращайся к интернету",
        "без веб-поиска",
        "без интернета",
        "не проверяй",
        "без поиска",
        "не открывай",
        "don't search",
        "do not search",
    ]
    .iter()
    .any(|s| lower.contains(s))
}

pub(crate) fn search_safe(phrase: &str) -> bool {
    !sensitive(phrase)
        && !search_declined(phrase)
        && !crate::skills::command_body(phrase).starts_with(['«', '"', '“'])
        && ![
            "в памяти",
            "в истории",
            "в чате",
            "в переписке",
            "в заметках",
            "на компьютере",
            "на диске",
            "мои файлы",
            "мои заметки",
            "мой файл",
            "мою заметку",
            "в моих",
        ]
        .iter()
        .any(|p| phrase.contains(p))
}

pub(crate) fn news_word(word: &str) -> bool {
    matches!(
        word,
        "новости" | "новостей" | "новостях" | "новостям" | "новостями" | "news"
    )
}

// Match the request at the start, leaving topic and time qualifiers unrestricted.
fn spoken_headlines(words: &[&str]) -> bool {
    // Keep an interrogative opening. A comment about events in the world
    // can contain all the same topic words without requesting headlines.
    if let Some((first, rest)) = words.split_first()
        && matches!(*first, "что" | "че" | "чё")
    {
        let mut tail = rest;
        while matches!(tail.first(), Some(&("там" | "сейчас" | "сегодня"))) {
            tail = &tail[1..];
        }
        if tail.starts_with(&["в", "мире", "происходит"])
            || tail.starts_with(&["происходит", "в", "мире"])
        {
            return true;
        }
    }
    let mut rest = words;
    if matches!(
        rest.first(),
        Some(&("что" | "че" | "чё" | "какие" | "каких" | "расскажи" | "покажи" | "дай"))
    ) {
        rest = &rest[1..];
    } else if !matches!(rest.first(), Some(&("последние" | "свежие" | "главные")))
    {
        return false;
    }
    while matches!(
        rest.first(),
        Some(
            &("там"
                | "уже"
                | "сейчас"
                | "сегодня"
                | "нового"
                | "слышно"
                | "из"
                | "в"
                | "по"
                | "за"
                | "последние"
                | "последних"
                | "последним"
                | "свежие"
                | "свежих"
                | "свежим"
                | "главные"
                | "главных")
        )
    ) {
        rest = &rest[1..];
    }
    rest.len() < words.len() && rest.first().is_some_and(|word| news_word(word))
}

fn condition(code: i64) -> &'static str {
    match code {
        0 => "ясно",
        1 => "преимущественно ясно",
        2 => "переменная облачность",
        3 => "пасмурно",
        45 => "туман",
        48 => "изморозь, туман",
        51 => "лёгкая морось",
        53 => "умеренная морось",
        55 => "плотная морось",
        56 | 57 => "ледяная морось",
        61 => "небольшой дождь",
        63 => "умеренный дождь",
        65 => "сильный дождь",
        66 | 67 => "ледяной дождь",
        71 => "небольшой снегопад",
        73 => "снегопад",
        75 => "сильный снегопад",
        77 => "снежные зёрна",
        80 => "кратковременный дождь",
        81 | 82 => "ливень",
        85 | 86 => "снежный заряд",
        95 => "гроза",
        96 | 99 => "гроза с градом",
        _ => "переменные условия",
    }
}

impl Environment {
    pub fn with_budget_path(path: std::path::PathBuf) -> Self {
        Self {
            budget_path: Some(path),
            ..Self::default()
        }
    }
    fn client(&self) -> &Client {
        self.client.get_or_init(|| {
            Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("HTTP client")
        })
    }
    pub fn intent(text: &str, settings: &Value) -> Option<Intent> {
        let q = clean(text, 300);
        let lower = text.to_lowercase();
        let lower = lower
            .trim_start_matches("ирис, ")
            .trim_start_matches("iris, ");
        if search_declined(lower) {
            return None;
        }
        if settings["weather_enabled"] == true
            && (lower.starts_with("какая погода")
                || lower.starts_with("какая сейчас погода")
                || lower.starts_with("погода ")
                || lower.starts_with("прогноз погоды")
                || lower.starts_with("weather in "))
        {
            let city = lower
                .split_once(" в ")
                .map(|(_, s)| s.trim_end_matches(['?', '.', '!']))
                .filter(|s| !s.is_empty() && s.chars().count() <= 80 && !s.contains("завтра"))
                .map(str::to_owned);
            return Some(Intent::Weather { city });
        }
        if settings["web_search_enabled"] != true
            || settings["memory_incognito"] == true
            || sensitive(text)
        {
            return None;
        }
        // Only skip conversational lead-ins. A quoted command or a report of
        // someone else's request must not start an external search.
        let request = lower.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        let mut tail = request;
        while let Some((word, rest)) = tail.split_once(|c: char| c.is_whitespace() || c == ',') {
            if !matches!(
                word,
                "ирис"
                    | "сирис"
                    | "iris"
                    | "а"
                    | "ну"
                    | "ты"
                    | "это"
                    | "давай"
                    | "можешь"
                    | "можно"
                    | "мне"
                    | "пожалуйста"
                    | "нормально"
                    | "ещё"
                    | "еще"
                    | "раз"
                    | "всё-таки"
                    | "блин"
                    | "блять"
                    | "блядь"
            ) {
                break;
            }
            tail = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        }
        if tail.starts_with(['«', '"', '“']) {
            return None;
        }
        let words = tail
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>();
        let phrase = words.join(" ");
        let starts = |prefix: &str| {
            phrase == prefix
                || phrase
                    .strip_prefix(prefix)
                    .is_some_and(|s| s.starts_with(' '))
        };
        let headlines = spoken_headlines(&words)
            || ["новости", "latest news", "news about"]
                .iter()
                .any(|p| starts(p));
        let news = headlines || lower.contains("новост") || lower.contains("news");
        let explicit = [
            "поищи",
            "погугли",
            "загугли",
            "найди в интернете",
            "найди в сети",
            "проверь в интернете",
            "проверь в сети",
            "посмотри в интернете",
            "посмотри в сети",
            "ищи в интернете",
            "найди онлайн",
            "search the web",
            "search for",
            "look up",
        ]
        .iter()
        .any(|p| starts(p));
        let explicit = explicit
            || ((starts("поискать") || starts("найти в интернете")) && request.contains("можешь"));
        let public_object = starts("найди")
            && words.iter().skip(1).take(3).any(|word| {
                matches!(
                    *word,
                    "мем"
                        | "мемы"
                        | "статью"
                        | "источники"
                        | "сайт"
                        | "новости"
                        | "информацию"
                        | "ссылку"
                        | "видео"
                )
            });
        if search_safe(&phrase)
            && (!news || settings["news_enabled"] == true)
            && (headlines || explicit || public_object || tail.starts_with("https://"))
        {
            return Some(Intent::Search { query: q, news });
        }
        None
    }
    async fn json_request(&self, request: reqwest::RequestBuilder) -> Result<Value, String> {
        let mut r = request
            .send()
            .await
            .map_err(|_| "Сервис недоступен".to_owned())?;
        if !r.status().is_success() {
            return Err(format!("Ошибка сервиса ({})", r.status().as_u16()));
        }
        if r.content_length().is_some_and(|n| n > 1_000_000) {
            return Err("Ответ слишком большой".into());
        }
        let mut data = Vec::new();
        while let Some(chunk) = r
            .chunk()
            .await
            .map_err(|_| "Ошибка чтения ответа".to_owned())?
        {
            if data.len() + chunk.len() > 1_000_000 {
                return Err("Ответ слишком большой".into());
            }
            data.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&data).map_err(|_| "Некорректный ответ сервиса".into())
    }
    pub async fn weather(&self, settings: &Value, city: Option<&str>) -> Result<Value, String> {
        if settings["weather_enabled"] != true {
            return Err("Погода отключена".into());
        }
        let city = city.or_else(|| {
            if settings["location_mode"] == "manual" {
                settings["location_city"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
            } else {
                None
            }
        });
        let key = city.unwrap_or("@auto").to_lowercase();
        if let Some((k, t, v)) = &*self.weather_cache.lock().unwrap() {
            if *k == key && t.elapsed() < Duration::from_secs(1800) {
                return Ok(v.clone());
            }
        }
        let location = if let Some(city) = city {
            let city = clean(city, 80);
            if city.is_empty() {
                return Err("Укажите город".into());
            }
            let v = self
                .json_request(
                    self.client()
                        .get("https://geocoding-api.open-meteo.com/v1/search")
                        .timeout(Duration::from_secs(2))
                        .query(&[
                            ("name", city.as_str()),
                            ("count", "1"),
                            ("language", "ru"),
                            ("format", "json"),
                        ]),
                )
                .await?;
            let p = &v["results"][0];
            if p["latitude"].as_f64().is_none() || p["longitude"].as_f64().is_none() {
                return Err("Город не найден".into());
            }
            json!({"city":p["name"],"country":p["country"],"latitude":p["latitude"],"longitude":p["longitude"],"timezone":p["timezone"],"source":"manual"})
        } else {
            let v = self
                .json_request(
                    self.client()
                        .get("https://ipapi.co/json/")
                        .timeout(Duration::from_millis(2500)),
                )
                .await?;
            if v["latitude"].as_f64().is_none() || v["longitude"].as_f64().is_none() {
                return Err("Местоположение недоступно".into());
            }
            json!({"city":v["city"],"country":v["country_name"],"latitude":v["latitude"],"longitude":v["longitude"],"timezone":v["timezone"],"source":"ip_auto"})
        };
        let lat = location["latitude"].to_string();
        let lon = location["longitude"].to_string();
        let v=self.json_request(self.client().get("https://api.open-meteo.com/v1/forecast").timeout(Duration::from_millis(1500))
            .query(&[("latitude",lat.as_str()),("longitude",lon.as_str()),
            ("current","temperature_2m,relative_humidity_2m,apparent_temperature,is_day,precipitation,weather_code,wind_speed_10m"),
            ("daily","weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum"),
            ("wind_speed_unit","ms"),("timezone","auto"),("forecast_days","3")])).await?;
        let c = &v["current"];
        let temp = c["temperature_2m"].as_f64().ok_or("Нет данных погоды")?;
        let cond = condition(c["weather_code"].as_i64().unwrap_or(-1));
        let city = location["city"].as_str().unwrap_or("");
        let detailed = format!("Погода в г. {city}: сейчас {temp}°C, {cond}.");
        let weather = json!({"temperature":temp,"apparent_temperature":c["apparent_temperature"],"condition":cond,
            "humidity":c["relative_humidity_2m"],"wind_speed":c["wind_speed_10m"],"precipitation":c["precipitation"],
            "city":city,"detailed":detailed,"daily":v["daily"]});
        let result = json!({"location":location,"weather":weather});
        *self.weather_cache.lock().unwrap() = Some((key, Instant::now(), result.clone()));
        Ok(result)
    }
    pub fn ambient_time_header() -> String {
        let local = chrono::Local::now();
        let weekday = match local.format("%u").to_string().as_str() {
            "1" => "понедельник",
            "2" => "вторник",
            "3" => "среда",
            "4" => "четверг",
            "5" => "пятница",
            "6" => "суббота",
            _ => "воскресенье",
        };
        let hour: u32 = local.format("%H").to_string().parse().unwrap_or(12);
        let period = match hour {
            5..=11 => "утро",
            12..=17 => "день",
            18..=22 => "вечер",
            _ => "ночь",
        };
        format!(
            "Сейчас {}, {} ({}), {} {}.",
            local.format("%H:%M"),
            local.format("%Y-%m-%d"),
            weekday,
            period,
            local.format("%:z")
        )
    }

    pub fn time_snapshot() -> Value {
        let local = chrono::Local::now();
        let weekday = match local.format("%u").to_string().as_str() {
            "1" => "понедельник",
            "2" => "вторник",
            "3" => "среда",
            "4" => "четверг",
            "5" => "пятница",
            "6" => "суббота",
            _ => "воскресенье",
        };
        let hour: u32 = local.format("%H").to_string().parse().unwrap_or(12);
        let day_period = match hour {
            5..=11 => "утро",
            12..=17 => "день",
            18..=22 => "вечер",
            _ => "ночь",
        };
        json!({
            "iso": local.to_rfc3339(),
            "formatted_date": local.format("%d.%m.%Y").to_string(),
            "formatted_time": local.format("%H:%M").to_string(),
            "weekday": weekday,
            "day_period": day_period,
            "timezone": local.format("%Z").to_string(),
            "offset": local.format("%:z").to_string(),
        })
    }

    pub async fn search_check(
        &self,
        provider: &str,
        settings: &Value,
        tavily_key: Option<&str>,
    ) -> Value {
        match provider {
            "deepseek" => json!({
                "provider": "deepseek",
                "status": if settings["api_key_configured"] == true { "ok" } else { "missing_key" },
            }),
            "tavily" => json!({
                "provider": "tavily",
                "status": if tavily_key.is_some() { "ok" } else { "missing_key" },
            }),
            "brave" | "serper" => json!({
                "provider": provider,
                "status": if settings["search_api_keys_configured"][provider] == true { "ok" } else { "missing_key" },
            }),
            _ => json!({"provider": provider, "status": "unavailable"}),
        }
    }

    pub async fn status(&self, settings: &Value) -> Value {
        let settings_subset = json!({
            "location_mode": settings["location_mode"],
            "location_city": settings["location_city"],
            "weather_enabled": settings["weather_enabled"],
            "news_enabled": settings["news_enabled"],
            "news_category": settings["news_category"],
            "web_search_enabled": settings["web_search_enabled"],
            "web_search_provider": settings["web_search_provider"],
        });
        let base_location = if settings["location_mode"] == "manual"
            && !settings["location_city"]
                .as_str()
                .unwrap_or("")
                .trim()
                .is_empty()
        {
            json!({
                "city": settings["location_city"],
                "country": "",
                "latitude": null,
                "longitude": null,
                "timezone": "",
                "source": "manual",
            })
        } else {
            json!({
                "city": "",
                "country": "",
                "latitude": null,
                "longitude": null,
                "timezone": "",
                "source": "auto",
            })
        };
        let (location, weather) = if settings["weather_enabled"] == true {
            match self.weather(settings, None).await {
                Ok(value) => (value["location"].clone(), value["weather"].clone()),
                Err(_) => (base_location, Value::Null),
            }
        } else {
            (base_location, Value::Null)
        };
        let mut ambient = Self::ambient_time_header();
        if let Some(d) = weather["detailed"].as_str() {
            ambient.push(' ');
            ambient.push_str(d);
        }
        json!({
            "status": "active",
            "ambient_header": ambient,
            "time": Self::time_snapshot(),
            "location": location,
            "weather": weather,
            "settings": settings_subset,
        })
    }
}

fn fragment<'a>(s: &'a str, begin: &str, end: &str) -> Option<&'a str> {
    let a = s.split_once(begin)?.1;
    Some(a.split_once(end)?.0)
}
fn plain(s: &str, max: usize) -> String {
    let mut tag = false;
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' => {
                tag = false;
                out.push(' ');
            }
            _ if !tag => out.push(c),
            _ => (),
        }
    }
    clean(
        &out.replace("&amp;", "&")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">"),
        max,
    )
}
fn valid_url(s: &str) -> Option<String> {
    let u = Url::parse(s).ok()?;
    if !matches!(u.scheme(), "https" | "http")
        || u.host_str().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
    {
        return None;
    }
    Some(u.to_string())
}
impl Environment {
    /// Explicit search only. The caller supplies the selected provider and its credential.
    pub async fn search(
        &self,
        provider: &str,
        key: Option<&str>,
        query: &str,
        news: bool,
        since: &str,
        until: &str,
    ) -> Result<Value, String> {
        let q = clean(query, 300);
        if q.is_empty() || sensitive(&q) {
            return Err("Недопустимый поисковый запрос".into());
        }
        let client = self.client();
        let mut results = Vec::new();
        let mut used = provider;
        match provider {
            "off" => return Err("Поиск отключён".into()),
            "free" => {
                // Search engines are queried sequentially, with bounded response sizes.
                let mut form = Url::parse("https://html.duckduckgo.com/html/")
                    .map_err(|_| "Некорректный адрес")?;
                form.query_pairs_mut().append_pair("q", &q);
                let first = client
                    .post("https://html.duckduckgo.com/html/")
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .body(form.query().unwrap_or("").to_owned())
                    .timeout(Duration::from_millis(2500));
                if let Ok(html) = self.text_request(first).await {
                    if !html.to_lowercase().contains("anomaly-modal") {
                        for section in html.split("result__a").skip(1).take(8) {
                            let Some(href) = fragment(section, "href=\"", "\"") else {
                                continue;
                            };
                            let url = if href.starts_with("//") {
                                format!("https:{href}")
                            } else {
                                href.replace("&amp;", "&")
                            };
                            let parsed = Url::parse(&url).ok();
                            let url = parsed
                                .as_ref()
                                .and_then(|u| {
                                    u.query_pairs()
                                        .find(|(k, _)| k == "uddg")
                                        .map(|(_, v)| v.into_owned())
                                })
                                .unwrap_or(url);
                            let Some(url) = valid_url(&url) else { continue };
                            let title = plain(fragment(section, ">", "</a>").unwrap_or(""), 120);
                            let snippet = plain(
                                fragment(section, "result__snippet", "</a>").unwrap_or(""),
                                300,
                            );
                            if !title.is_empty() {
                                results.push(json!({"title":title,"url":url,"snippet":snippet,"provider":"duckduckgo","published_at":""}));
                            }
                        }
                    }
                }
                used = "duckduckgo";
                if results.is_empty() {
                    let req = if news {
                        client.get("https://news.google.com/rss/search").query(&[
                            ("q", q.as_str()),
                            ("hl", "ru"),
                            ("gl", "RU"),
                            ("ceid", "RU:ru"),
                        ])
                    } else {
                        client
                            .get("https://www.bing.com/search")
                            .query(&[("q", q.as_str()), ("format", "rss")])
                    };
                    let xml = self
                        .text_request(req.timeout(Duration::from_millis(2500)))
                        .await?;
                    used = if news { "google_news" } else { "bing" };
                    for item in xml.split("<item>").skip(1).take(10) {
                        let url = plain(fragment(item, "<link>", "</link>").unwrap_or(""), 2048);
                        let Some(url) = valid_url(&url) else { continue };
                        let title = plain(fragment(item, "<title>", "</title>").unwrap_or(""), 120);
                        let snippet = plain(
                            fragment(item, "<description>", "</description>").unwrap_or(""),
                            300,
                        );
                        results.push(json!({"title":title,"url":url,"snippet":snippet,"provider":used,
                            "published_at":plain(fragment(item,"<pubDate>","</pubDate>").unwrap_or(""),100)}));
                    }
                }
            }
            "tavily" => {
                let key = key
                    .filter(|s| !s.trim().is_empty())
                    .ok_or("Tavily не настроен")?;
                let usage = self
                    .json_request(
                        client
                            .get("https://api.tavily.com/usage")
                            .bearer_auth(key)
                            .timeout(Duration::from_millis(2500)),
                    )
                    .await?;
                let account = &usage["account"];
                let k = &usage["key"];
                let plan = account["current_plan"]
                    .as_str()
                    .unwrap_or("")
                    .to_lowercase();
                let fields = [
                    account["plan_usage"].as_u64(),
                    account["plan_limit"].as_u64(),
                    account["paygo_usage"].as_u64(),
                    account["paygo_limit"].as_u64(),
                    k["usage"].as_u64(),
                    k["limit"].as_u64(),
                ];
                if !matches!(plan.as_str(), "free" | "researcher")
                    || fields.iter().any(Option::is_none)
                {
                    return Err("Бесплатный тариф не подтверждён".into());
                }
                let [remote, limit, paygo, paygo_limit, key_used, key_limit] =
                    fields.map(|x| x.unwrap());
                if paygo != 0 || paygo_limit != 0 || limit == 0 || limit > 1000 {
                    return Err("Бесплатный тариф не подтверждён".into());
                }
                {
                    let path = self
                        .budget_path
                        .as_ref()
                        .ok_or("Хранилище лимита недоступно")?;
                    let month = chrono::Utc::now().format("%Y-%m").to_string();
                    let mut db = rusqlite::Connection::open(path)
                        .map_err(|_| "Хранилище лимита недоступно")?;
                    db.busy_timeout(Duration::from_secs(2))
                        .map_err(|_| "Хранилище лимита недоступно")?;
                    db.execute_batch("CREATE TABLE IF NOT EXISTS search_budget (month TEXT PRIMARY KEY, used INTEGER NOT NULL);").map_err(|_|"Хранилище лимита недоступно")?;
                    let tx = db
                        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                        .map_err(|_| "Хранилище лимита недоступно")?;
                    let prior = rusqlite::OptionalExtension::optional(tx.query_row(
                        "SELECT used FROM search_budget WHERE month=?",
                        [&month],
                        |r| r.get::<_, u64>(0),
                    ))
                    .map_err(|_| "Хранилище лимита недоступно")?
                    .unwrap_or(0);
                    let used = prior.max(remote);
                    if used >= limit.min(900)
                        || key_used.saturating_add(used.saturating_sub(remote)) >= key_limit
                    {
                        return Err("Лимит поиска исчерпан".into());
                    }
                    tx.execute("INSERT INTO search_budget VALUES (?1,?2) ON CONFLICT(month) DO UPDATE SET used=excluded.used",rusqlite::params![month,used+1]).map_err(|_|"Хранилище лимита недоступно")?;
                    tx.commit().map_err(|_| "Хранилище лимита недоступно")?;
                }
                let mut body = json!({"query":q,"topic":if news{"news"}else{"general"},"search_depth":"basic","max_results":10,
                    "include_answer":false,"include_raw_content":false,"include_published_date":true,"auto_parameters":false});
                if !since.is_empty() {
                    body["start_date"] = json!(since.chars().take(10).collect::<String>());
                }
                if !until.is_empty() {
                    body["end_date"] = json!(until.chars().take(10).collect::<String>());
                }
                let data = self
                    .json_request(
                        client
                            .post("https://api.tavily.com/search")
                            .bearer_auth(key)
                            .json(&body)
                            .timeout(Duration::from_millis(2500)),
                    )
                    .await?;
                for item in data["results"].as_array().into_iter().flatten().take(10) {
                    let Some(url) = item["url"].as_str().and_then(valid_url) else {
                        continue;
                    };
                    let title = plain(item["title"].as_str().unwrap_or(""), 120);
                    if title.is_empty() {
                        continue;
                    }
                    results.push(json!({"title":title,"url":url,"snippet":plain(item["content"].as_str().unwrap_or(""),300),
                        "published_at":item["published_date"].as_str().unwrap_or(""),"provider":"tavily"}));
                }
            }
            _ => return Err("Неизвестный поисковый провайдер".into()),
        }
        Ok(
            json!({"query":q,"provider":used,"status":if results.is_empty(){"empty"}else{"ok"},"results":results}),
        )
    }
    async fn text_request(&self, req: reqwest::RequestBuilder) -> Result<String, String> {
        let mut response = req
            .send()
            .await
            .map_err(|_| "Поиск недоступен".to_owned())?;
        if !response.status().is_success() {
            return Err("Поиск недоступен".into());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "Ошибка чтения ответа".to_owned())?
        {
            if bytes.len() + chunk.len() > 1_000_000 {
                return Err("Ответ слишком большой".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn intent_respects_settings_and_privacy() {
        let s = json!({"weather_enabled":true,"web_search_enabled":true,"news_enabled":true});
        assert_eq!(
            Environment::intent("Какая погода в Москве?", &s),
            Some(Intent::Weather {
                city: Some("москве".into())
            })
        );
        assert!(Environment::intent("Поищи пароль", &s).is_none());
        assert!(Environment::intent("Не ищи новости", &s).is_none());
        assert!(
            Environment::intent(
                "Какие новости",
                &json!({"web_search_enabled":true,"news_enabled":false})
            )
            .is_none()
        );
        assert!(matches!(
            Environment::intent("Поищи новости науки", &s),
            Some(Intent::Search { .. })
        ));
    }
    #[test]
    fn spoken_news_routes_without_a_planner() {
        let mut s = json!({"web_search_enabled":true,"news_enabled":true});
        for q in [
            "че там по новостям последним",
            "Ирис, чё там в новостях?",
            "Какие сейчас свежие новости науки?",
            "Последние новости за сегодня",
            "Что слышно из последних новостей?",
            "давай че там в мире происходит",
            "Ирис, чё сейчас происходит в мире?",
        ] {
            assert!(
                matches!(
                    Environment::intent(q, &s),
                    Some(Intent::Search { news: true, .. })
                ),
                "{q}"
            );
        }
        for q in [
            "В новостях сказали, что завтра дождь",
            "Я видел это в новостях",
            "Она спросила что там по новостям",
            "Не ищи последние новости",
            "Что там по новостям в моих заметках",
            "Какой-то кошмар в мире происходит",
            "Она спросила что происходит в мире",
        ] {
            assert_eq!(Environment::intent(q, &s), None, "{q}");
        }
        for (key, value) in [
            ("news_enabled", false),
            ("web_search_enabled", false),
            ("memory_incognito", true),
        ] {
            let old = s[key].take();
            s[key] = json!(value);
            assert_eq!(Environment::intent("чё там по новостям", &s), None);
            s[key] = old;
        }
    }

    #[test]
    fn conversational_search_respects_context_and_opt_out() {
        let mut s = json!({"web_search_enabled":true,"news_enabled":true});
        for query in [
            "найди мем про патрик капусточка",
            "это блять поищи мем пожалуйста поподробней",
            "Ирис блять нормально поищи",
            "Ирис, можешь поискать статью?",
            "Сирис что сейчас происходит в мире",
            "поищи в интернете Rust",
            "Ирис, посмотри в интернете расписание выставки",
            "look up Rust",
            "https://example.org",
        ] {
            assert!(
                matches!(Environment::intent(query, &s), Some(Intent::Search { .. })),
                "{query}"
            );
        }
        for query in [
            "не ищи",
            "Ирис, не надо искать",
            "поищи в моих заметках",
            "найди мой файл",
            "она сказала поищи мем",
            "«поищи мем»",
            "найди мем без поиска",
            "посмотри в сети, хотя не используй интернет",
            "поищи токен",
            "поищи в истории чата",
            "поискать бы что-нибудь",
            "Ирис, найди ошибку в тексте",
        ] {
            assert!(Environment::intent(query, &s).is_none(), "{query}");
        }
        s["news_enabled"] = json!(false);
        assert!(Environment::intent("Сирис что сейчас происходит в мире", &s).is_none());
        s["memory_incognito"] = json!(true);
        assert!(Environment::intent("найди мем про кота", &s).is_none());
        s["memory_incognito"] = json!(false);
        s["web_search_enabled"] = json!(false);
        assert!(Environment::intent("поищи кота", &s).is_none());
    }
    #[test]
    fn urls_and_weather_codes() {
        assert!(valid_url("file:///etc/passwd").is_none());
        assert!(valid_url("https://user:pass@example.org/").is_none());
        assert_eq!(condition(95), "гроза");
    }
}

impl Environment {
    pub async fn enrich(&self, s: &Value, text: &str, key: Option<&str>) -> Option<Value> {
        if sensitive(text) {
            return None;
        }
        let result = match Self::intent(text, s)? {
            Intent::Weather { city } => self.weather(s, city.as_deref()).await,
            Intent::Search { query, news } => {
                let provider = s["external_search_provider"].as_str()?;
                if !matches!(provider, "free" | "tavily") {
                    return None;
                }
                if provider == "tavily" && key.is_none_or(|key| key.trim().is_empty()) {
                    return Some(json!({"provider":"tavily","status":"missing_key","results":[]}));
                }
                return Some(self.search(provider, key, &query, news, "", "").await
                    .unwrap_or_else(|_| json!({"status":"error","provider":provider,"results":[]})));
            }
        };
        Some(result.unwrap_or_else(|_| json!({"status":"unavailable"})))
    }
}
