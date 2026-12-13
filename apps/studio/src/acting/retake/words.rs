//! Strict word-order check for the bilingual CTC output. This is intentionally
//! separate from the edit-distance score used to rank imperfect takes.

pub(super) fn equivalent(expected: &str, heard: &str) -> bool {
    if expected.len().max(heard.len()) > 8192 {
        return false;
    }
    let (a, b) = (tokens(expected), tokens(heard));
    if a.is_empty() || a.len().max(b.len()) > 512 {
        return false;
    }
    let (mut a, mut b) = (&a[..], &b[..]);
    while let ([left, rest_a @ ..], [right, rest_b @ ..]) = (a, b) {
        if left == right {
            (a, b) = (rest_a, rest_b);
        } else if let Some(n) = spoken_number(left, b) {
            (a, b) = (rest_a, &b[n..]);
        } else if let Some(n) = spoken_number(right, a) {
            (a, b) = (&a[n..], rest_b);
        } else {
            return false;
        }
    }
    a.is_empty() && b.is_empty()
}

// Only known spellings of a complete word. In particular no generic
// transliteration, unvoicing of final consonants, or deletion of filler words.
fn spelling(s: &str) -> &str {
    match s {
        "j" | "jay" => "джей",
        "jason" => "джейсон",
        "jasonа" | "jasona" => "джейсона",
        "jasonу" | "jasonu" => "джейсону",
        "jasonом" | "jasonom" => "джейсоном",
        "jasonе" | "jasone" => "джейсоне",
        "lucia" | "lуcia" | "luсиa" | "лусia" | "лусиa" | "lucиa" => "лусия",
        "luciю" | "lusiю" => "лусию",
        "luciи" | "lusiи" => "лусии",
        "luciей" | "lusiей" => "лусией",
        "frankie" | "franky" | "фranki" => "фрэнки",
        "vicki" | "vicky" | "viki" | "wiki" | "вiki" | "vики" | "vikи" => "вики",
        "dunk" => "данк",
        "dаnka" | "danka" | "dunka" | "dunkа" => "данка",
        "dаnku" | "danku" | "dunku" | "dunkу" => "данку",
        "dаnkom" | "dankom" | "dunkom" | "dunkом" => "данком",
        "dunkе" => "данке",
        "donnie" | "donny" | "doni" => "донни",
        "tommy" => "томми",
        "caminos" | "kaminos" | "кaminos" => "каминос",
        "wilson" => "уилсон",
        "gates" | "гates" => "гейтс",
        "reins" | "rеins" => "рейнс",
        "gelhorn" | "gellhorn" => "геллхорн",
        "геlхорне" | "гелхорне" => "геллхорне",
        "гlorиana" | "gloriana" => "глориана",
        "loony" => "луни",
        "furi" | "furry" => "фурри",
        "bikini" => "бикини",
        "madam" => "мадам",
        "trailer" => "трейлер",
        "tacka" => "тачка",
        "sortir" => "сортир",
        "fу" => "фу",
        "касу" => "кассу",
        "выруливay" => "выруливай",
        "жivо" => "живо",
        "psin" => "псин",
        "wostorg" | "vostorg" => "восторг",
        "sirena" => "сирена",
        "rазузнает" => "разузнает",
        "оr" => "ор",
        "блять" => "блядь",
        "телик" => "телек",
        "аго" => "ого",
        "o" | "oh" => "о",
        "a" => "а",
        "oof" => "уф",
        _ => s,
    }
}

fn tokens(text: &str) -> Vec<String> {
    let s = text.to_lowercase().replace('ё', "е");
    let mut result = Vec::new();
    let mut chars = s.chars().peekable();
    let mut token = String::new();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        let number = token.ends_with(|ch: char| ch.is_ascii_digit());
        let digit = next.is_some_and(|ch| ch.is_ascii_digit());
        if c.is_alphanumeric()
            || (number && digit && matches!(c, '.' | ',' | ':' | '/' | '-' | '–' | '−'))
            || (number && c == '-' && matches!(next, Some('й' | 'я' | 'е')))
        {
            token.push(c);
            continue;
        }
        // A drawn-out vowel is one sound. Two distinct utterances separated
        // by whitespace or punctuation still have to appear twice.
        if matches!(c, '-' | '‑')
            && let Some(ch @ ('а' | 'о' | 'у' | 'э' | 'м')) = next
            && !token.is_empty()
            && token.chars().all(|v| v == ch)
        {
            continue;
        }
        if matches!(c, '-' | '‑')
            && next == Some('ф')
            && token.starts_with("пф")
            && token.trim_end_matches('ф') == "п"
        {
            continue;
        }
        add(&mut result, &token);
        token.clear();
        match c {
            '-' | '−' | '+'
                if digit
                    || chars
                        .clone()
                        .find(|c| !c.is_whitespace())
                        .is_some_and(|c| c.is_ascii_digit()) =>
            {
                result.push(if c == '+' { "плюс" } else { "минус" }.into());
            }
            '%' | '₽' | '$' | '€' | '№' => result.push(c.into()),
            _ => {}
        }
    }
    add(&mut result, &token);
    result
}

fn add(out: &mut Vec<String>, token: &str) {
    if token.is_empty() {
        return;
    }
    if matches!(token, "бтр" | "btr") {
        out.extend(["бэ", "тэ", "эр"].map(String::from));
        return;
    }
    if token == "неа" {
        out.extend(["не", "а"].map(String::from));
        return;
    }
    if token == "дохрена" {
        out.extend(["до", "хрена"].map(String::from));
        return;
    }
    if token.starts_with("пф") && token.trim_end_matches('ф') == "п" {
        out.push("пф".into());
        return;
    }
    if token == "падлу" && out.last().is_some_and(|s| s == "в") {
        *out.last_mut().unwrap() = "впадлу".into();
        return;
    }
    if let Some(ch @ ('а' | 'о' | 'у' | 'э' | 'м')) = token.chars().next()
        && token.chars().all(|c| c == ch)
    {
        out.push(ch.into());
        return;
    }
    // Keep the exact number of syllables. «Хе-хе» may not disappear.
    for (syllable, ru) in [("ha", "ха"), ("he", "хе"), ("ха", "ха"), ("хе", "хе")] {
        if token.starts_with(syllable)
            && token.len().is_multiple_of(syllable.len())
            && token
                .as_bytes()
                .chunks(syllable.len())
                .all(|part| part == syllable.as_bytes())
        {
            out.extend((0..token.len() / syllable.len()).map(|_| ru.into()));
            return;
        }
    }
    out.push(spelling(token).into());
}

// Compare one complete numeral to its spoken form on the opposite side.
// Never collapse adjacent digit groups, trim leading zeros or conflate a
// cardinal with an ordinal. Cover the radio codes used by police::spoken.
fn spoken_number(number: &str, words: &[String]) -> Option<usize> {
    if !number.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let mut parts = Vec::with_capacity(7);
    match number {
        "451-й" => parts.extend(["четыреста", "пятьдесят", "первый"]),
        "930-й" => parts.extend(["девятьсот", "тридцатый"]),
        "9-я" => parts.push("девятая"),
        "10-33" => parts.extend(["десять", "тридцать", "три"]),
        "0" => parts.push("ноль"),
        _ => {
            if number.starts_with('0') || number.len() > 6 {
                return None;
            }
            let value = number.parse::<usize>().ok()?;
            let thousands = value / 1000;
            if thousands > 0 {
                group(thousands, true, &mut parts);
                parts.push(match (thousands % 100, thousands % 10) {
                    (11..=14, _) => "тысяч",
                    (_, 1) => "тысяча",
                    (_, 2..=4) => "тысячи",
                    _ => "тысяч",
                });
            }
            group(value % 1000, false, &mut parts);
        }
    }
    let n = parts.len();
    if n == 0 || words.len() < n {
        return None;
    }
    let same = parts
        .iter()
        .zip(words)
        .enumerate()
        .all(|(i, (&word, heard))| {
            word == heard
                || i + 1 == n
                    && matches!(
                        (word, heard.as_str()),
                        ("один", "одна" | "одно") | ("два", "две")
                    )
        });
    same.then_some(n)
}

fn group(value: usize, feminine: bool, out: &mut Vec<&'static str>) {
    const UNITS: [&str; 20] = [
        "",
        "один",
        "два",
        "три",
        "четыре",
        "пять",
        "шесть",
        "семь",
        "восемь",
        "девять",
        "десять",
        "одиннадцать",
        "двенадцать",
        "тринадцать",
        "четырнадцать",
        "пятнадцать",
        "шестнадцать",
        "семнадцать",
        "восемнадцать",
        "девятнадцать",
    ];
    const TENS: [&str; 10] = [
        "",
        "",
        "двадцать",
        "тридцать",
        "сорок",
        "пятьдесят",
        "шестьдесят",
        "семьдесят",
        "восемьдесят",
        "девяносто",
    ];
    const HUNDREDS: [&str; 10] = [
        "",
        "сто",
        "двести",
        "триста",
        "четыреста",
        "пятьсот",
        "шестьсот",
        "семьсот",
        "восемьсот",
        "девятьсот",
    ];
    if value >= 100 {
        out.push(HUNDREDS[value / 100]);
    }
    let mut rest = value % 100;
    if rest >= 20 {
        out.push(TENS[rest / 10]);
        rest %= 10;
    }
    match (feminine, rest) {
        (_, 0) => {}
        (true, 1) => out.push("одна"),
        (true, 2) => out.push("две"),
        _ => out.push(UNITS[rest]),
    }
}

#[cfg(test)]
mod tests {
    use super::equivalent;

    #[test]
    fn bilingual_spellings_and_stretched_vowels() {
        for (text, heard) in [
            ("Джей, вроде... Вроде всё.", "j вроде вроде все"),
            ("Ладно. Пусть Джей разузнает.", "ладно пусть j rазузнает"),
            ("Лусия. Я Фрэнки Восторг.", "luсиa я frankie восторг"),
            ("О-о! Поделиться с тобой?", "oh поделиться с тобой"),
            ("Э-э-э, Данк?", "ээ dunk"),
            ("Кто Вики?", "кто вiki"),
            ("Хе-хе, ха-ха-ха!", "he he hahaha"),
            ("Мне не в падлу.", "мне не впадлу"),
            ("Не-а... Один, блядь, ор.", "неа один блять оr"),
            ("Пф-ф-ф, Каминос.", "пф кaminos"),
            ("У нас угнали бэ тэ эр.", "у нас угнали btr"),
            ("Смотри телик.", "смотри телек"),
            ("Ого, всё на виду.", "аго все на виду"),
            ("Помнишь Данка?", "помнишь dаnka"),
            ("С Данком и Джейсоном.", "с dunkом и jasonom"),
            ("С Лусией в Глориана-Ки.", "с luciей в гlorиana ки"),
            ("Живо! Из-за этих псин!", "жivо из за этих psin"),
            ("Бикини с флагом.", "bikini с флагом"),
            ("А как же трейлер?", "а как же trailer"),
            ("Это от Вики.", "это от vikи"),
            ("В Геллхорне их до хрена!", "в геlхорне их дохрена"),
            ("В Геллхорне.", "в гелхорне"),
            ("Откуда тачка?", "откуда tacka"),
            ("Милая, кассу!", "милая касу"),
            ("Фу… Правда?", "fу правда"),
            ("Очень приятно, мадам.", "очень приятно madam"),
            ("В сортир.", "в sortir"),
            ("Отсюда выруливай!", "отсюда выруливay"),
        ] {
            assert!(equivalent(text, heard), "{text}");
        }
    }

    #[test]
    fn numbers_match_complete_words() {
        for (number, words) in [
            ("0", "ноль"),
            ("22", "двадцать две"),
            ("100", "сто"),
            ("185", "сто восемьдесят пять"),
            ("451-й", "четыреста пятьдесят первый"),
            ("10-33", "десять тридцать три"),
            ("930-й", "девятьсот тридцатый"),
            ("9-я", "девятая"),
            ("-19", "минус девятнадцать"),
            ("21105", "двадцать одна тысяча сто пять"),
            ("12000", "двенадцать тысяч"),
            ("402006", "четыреста две тысячи шесть"),
        ] {
            assert!(equivalent(number, words), "{number}");
            assert!(equivalent(words, number), "{number}");
        }
    }

    #[test]
    fn replacements_omissions_and_extra_speech_are_not_equivalent() {
        for (text, heard) in [
            ("", ""),
            ("...", "..."),
            ("Джей, вроде... Вроде всё.", "j вроде все"),
            ("Вики не пришла", "viki пришла"),
            ("Ни слова", "не слова"),
            ("Не-а, Джей", "а j"),
            ("Пф-ф-ф, Каминос", "пф kaninos"),
            ("БТР", "бэ эр"),
            ("О, э... Вы вправе молчать", "a ээ вы вправе молчать"),
            ("О, о, о", "о"),
            ("ха-ха", "ха"),
            ("Да, э-э, тут", "да тут"),
            ("Я Фрэнки Восторг", "я frankie"),
            ("Данк", "данка"),
            ("Помнишь Данка?", "помнишь dunk"),
            ("Трейлеры", "trailer"),
            ("А как же мой трейлер?", "а как же trailer"),
            ("В Геллхорне их до хрена", "в геlхорне дохрена"),
            ("Открой кассу", "открой касса"),
            ("Вот", "what"),
            ("Пошёл вон", "пошел of"),
            ("Лусию", "lucia"),
            ("Джейсону", "jasonа"),
            ("Сейчас на мели", "сейчас на меле"),
            ("Уже еду", "уже иду"),
            ("У вас с Дениз", "у вас денис"),
            (
                "Скажи, у вас там кто был вчера утром?",
                "скажи у вас там кто был вчера вечером",
            ),
            ("рог изобилия", "рок изобилия"),
            ("А байки?", "абайки"),
            ("Код 007", "код семь"),
            ("-5", "5"),
            ("- 5", "пять"),
            ("2,5", "25"),
            ("2,5", "2 5"),
            ("10-33", "10-32"),
            ("451-й", "четыреста пятьдесят один"),
            ("25", "20 5"),
            ("курс 185", "курс сто восемьдесят"),
            ("2 машины", "три машины"),
            ("100%", "сто"),
            ("нет 5", "пять нет"),
        ] {
            assert!(!equivalent(text, heard), "{text} / {heard}");
        }
    }
}
