//! The picture an agent shows beside its name: the one an administrator
//! chose, else that of the word it is called, else a pattern the panel and
//! the app draw from its id.

use koine_protocol::AgentIdentity;

/// Most characters of a chosen picture: an emoji can join several.
const MAX_CHARS: usize = 12;

/// An agent's chosen picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// The agent.
    pub agent: AgentIdentity,
    /// An emoji.
    pub emoji: String,
}

/// `text` as a picture: one emoji, or several characters that make one.
/// Nothing that reads as text, nor that changes what is around it.
pub fn parse(text: &str) -> Option<&str> {
    let text = text.trim();
    let drawn = |c: char| !c.is_ascii() && !c.is_alphanumeric();
    // Joiners and variation selectors draw nothing alone.
    let joins = |c: char| matches!(c, '\u{200d}' | '\u{fe0f}' | '\u{e0020}'..='\u{e007f}');
    let hides = |c: char| {
        c.is_control()
            || c.is_whitespace()
            || matches!(c, '\u{200b}' | '\u{200c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    let fits = text.chars().count() <= MAX_CHARS
        && text.chars().all(|c| drawn(c) && !hides(c))
        && text.chars().any(|c| !joins(c));
    fits.then_some(text)
}

/// The words koine names agents with that have a picture, each its own.
pub const WORDS: &[(&str, &str)] = &[
    ("acorn", "🌰"),
    ("agave", "🌵"),
    ("alder", "🌳"),
    ("aloe", "🪴"),
    ("amber", "🟠"),
    ("anvil", "⚒️"),
    ("apple", "🍎"),
    ("apron", "🧑‍🍳"),
    ("arch", "🌉"),
    ("atlas", "🗺️"),
    ("axle", "⚙️"),
    ("azure", "🔵"),
    ("badge", "📛"),
    ("bagel", "🥯"),
    ("banjo", "🪕"),
    ("barge", "🚢"),
    ("bark", "🐕"),
    ("basin", "🛁"),
    ("beach", "🏖️"),
    ("beam", "🔆"),
    ("bean", "🫘"),
    ("bear", "🐻"),
    ("bell", "🔔"),
    ("berry", "🫐"),
    ("bison", "🦬"),
    ("blaze", "🔥"),
    ("blink", "👁️"),
    ("bloom", "🌸"),
    ("bluff", "⛰️"),
    ("boat", "⛵"),
    ("bolt", "⚡"),
    ("bongo", "🪘"),
    ("brass", "🎺"),
    ("brick", "🧱"),
    ("broom", "🧹"),
    ("cabin", "🛖"),
    ("cacao", "🍫"),
    ("cairn", "🪨"),
    ("camel", "🐫"),
    ("cameo", "🎬"),
    ("candy", "🍬"),
    ("canoe", "🛶"),
    ("cape", "🦸"),
    ("cargo", "📦"),
    ("charm", "🧿"),
    ("chess", "♟️"),
    ("chime", "🎐"),
    ("cider", "🍺"),
    ("clay", "🏺"),
    ("cliff", "🧗"),
    ("cloud", "☁️"),
    ("clove", "🧄"),
    ("coast", "🌊"),
    ("cocoa", "☕"),
    ("comet", "☄️"),
    ("cork", "🍾"),
    ("crab", "🦀"),
    ("crane", "🏗️"),
    ("crest", "🛡️"),
    ("crisp", "🥬"),
    ("crown", "👑"),
    ("crumb", "🍪"),
    ("cube", "🧊"),
    ("daisy", "🌼"),
    ("dart", "🎯"),
    ("dawn", "🌅"),
    ("delta", "🔺"),
    ("denim", "👖"),
    ("depot", "🏬"),
    ("dingo", "🦊"),
    ("disc", "💿"),
    ("dove", "🕊️"),
    ("drum", "🥁"),
    ("dune", "🏜️"),
    ("dusk", "🌇"),
    ("eagle", "🦅"),
    ("easel", "🎨"),
    ("ebony", "🎱"),
    ("echo", "📣"),
    ("ember", "🧯"),
    ("fable", "📖"),
    ("fawn", "🦌"),
    ("ferry", "⛴️"),
    ("field", "🌾"),
    ("finch", "🐤"),
    ("flame", "🕯️"),
    ("flint", "🏹"),
    ("flora", "💐"),
    ("flute", "🪈"),
    ("foam", "🧼"),
    ("forge", "🔨"),
    ("frog", "🐸"),
    ("frost", "❄️"),
    ("fudge", "🍮"),
    ("gale", "🌪️"),
    ("gecko", "🦎"),
    ("geode", "💠"),
    ("ghost", "👻"),
    ("globe", "🌍"),
    ("glow", "✨"),
    ("gnome", "🧙"),
    ("goose", "🪿"),
    ("grape", "🍇"),
    ("hare", "🐇"),
    ("helm", "☸️"),
    ("hive", "🐝"),
    ("holly", "🎄"),
    ("honey", "🍯"),
    ("hound", "🐩"),
    ("husky", "🐺"),
    ("igloo", "🏔️"),
    ("iris", "🪻"),
    ("isle", "🏝️"),
    ("ivory", "🐘"),
    ("jade", "🟢"),
    ("jelly", "🪼"),
    ("jewel", "💍"),
    ("jolly", "😄"),
    ("juice", "🧃"),
    ("kale", "🥦"),
    ("kite", "🪁"),
    ("kiwi", "🥝"),
    ("koala", "🐨"),
    ("lamp", "💡"),
    ("lance", "🔱"),
    ("lark", "🎶"),
    ("latch", "🔒"),
    ("lava", "🌋"),
    ("leaf", "🍃"),
    ("lemon", "🍋"),
    ("linen", "🧺"),
    ("lodge", "🏕️"),
    ("loom", "🪡"),
    ("lotus", "🪷"),
    ("lunar", "🌙"),
    ("lunch", "🍱"),
    ("lute", "🎸"),
    ("lynx", "🐈"),
    ("magma", "🟥"),
    ("mango", "🥭"),
    ("maple", "🍁"),
    ("melon", "🍈"),
    ("mint", "🍀"),
    ("mist", "🌫️"),
    ("mocha", "🧋"),
    ("moon", "🌕"),
    ("moose", "🫎"),
    ("moss", "🌿"),
    ("moth", "🦋"),
    ("mule", "🫏"),
    ("mural", "🖼️"),
    ("navy", "⚓"),
    ("nest", "🪺"),
    ("newt", "🐉"),
    ("noble", "🤴"),
    ("north", "🧭"),
    ("nova", "🌟"),
    ("ocean", "🐠"),
    ("olive", "🫒"),
    ("orbit", "🪐"),
    ("orca", "🐋"),
    ("otter", "🦦"),
    ("oven", "🥧"),
    ("palm", "🌴"),
    ("panda", "🐼"),
    ("pansy", "🌺"),
    ("paper", "📄"),
    ("pasta", "🍝"),
    ("patio", "🪑"),
    ("peach", "🍑"),
    ("pearl", "🦪"),
    ("pecan", "🥜"),
    ("petal", "🏵️"),
    ("piano", "🎹"),
    ("pilot", "🧑‍✈️"),
    ("pine", "🌲"),
    ("pixel", "👾"),
    ("plaza", "⛲"),
    ("plum", "🟣"),
    ("plume", "🪶"),
    ("polar", "🐻‍❄️"),
    ("pond", "🦆"),
    ("poppy", "🥀"),
    ("prism", "🌈"),
    ("puma", "🐆"),
    ("quail", "🐓"),
    ("quill", "🖋️"),
    ("quilt", "🛏️"),
    ("radar", "📡"),
    ("rain", "🌧️"),
    ("ranch", "🤠"),
    ("raven", "🐦‍⬛"),
    ("reef", "🪸"),
    ("river", "🏞️"),
    ("robin", "🐦"),
    ("rose", "🌹"),
    ("rover", "🚙"),
    ("ruby", "♦️"),
    ("rune", "🔮"),
    ("sage", "🦉"),
    ("sail", "🛥️"),
    ("salt", "🧂"),
    ("scarf", "🧣"),
    ("scout", "🔭"),
    ("seal", "🦭"),
    ("shade", "⛱️"),
    ("sheep", "🐑"),
    ("shell", "🐚"),
    ("silk", "👘"),
    ("skiff", "🚤"),
    ("slate", "🗒️"),
    ("sleet", "🌨️"),
    ("sloth", "🦥"),
    ("smoke", "💨"),
    ("snail", "🐌"),
    ("snow", "☃️"),
    ("solar", "☀️"),
    ("sonar", "🔊"),
    ("spark", "🎇"),
    ("spice", "🌶️"),
    ("spoon", "🥄"),
    ("sprig", "🌱"),
    ("squid", "🦑"),
    ("star", "⭐"),
    ("stone", "🗿"),
    ("stork", "👶"),
    ("storm", "⛈️"),
    ("sugar", "🍭"),
    ("surf", "🏄"),
    ("swan", "🦢"),
    ("swift", "🏎️"),
    ("tango", "💃"),
    ("teal", "🩵"),
    ("tent", "⛺"),
    ("tiger", "🐯"),
    ("toad", "🍄"),
    ("tonic", "🧪"),
    ("torch", "🔦"),
    ("tower", "🗼"),
    ("trail", "🥾"),
    ("trout", "🎣"),
    ("tulip", "🌷"),
    ("tuna", "🐟"),
    ("umbra", "🌑"),
    ("union", "🤝"),
    ("vapor", "♨️"),
    ("vault", "🏦"),
    ("viola", "🎻"),
    ("vista", "🌄"),
    ("wagon", "🚃"),
    ("waltz", "🩰"),
    ("whale", "🐳"),
    ("wind", "🌬️"),
    ("wolf", "🐾"),
    ("wool", "🐏"),
    ("wren", "🐣"),
    ("yacht", "🛳️"),
    ("yarn", "🧶"),
    ("yeti", "🦣"),
    ("yodel", "🎤"),
    ("yolk", "🍳"),
    ("zebra", "🦓"),
    ("zest", "🍊"),
    ("zone", "🚧"),
];

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn each_word_is_one_of_koines_with_a_picture_of_its_own() {
        let known: HashSet<&str> = koine_protocol::alias::vocabulary()
            .iter()
            .copied()
            .collect();
        let mut pictures = HashSet::new();
        for (word, emoji) in WORDS {
            assert!(known.contains(word), "{word}");
            assert_eq!(parse(emoji), Some(*emoji), "{word}");
            assert!(pictures.insert(emoji), "{word} repeats {emoji}");
        }
    }

    #[test]
    fn only_an_emoji_is_a_picture() {
        for good in ["🦊", " 🐻‍❄️ ", "🇪🇸", "♟️", "🧑🏽‍🚀"] {
            assert_eq!(parse(good), Some(good.trim()), "{good}");
        }
        let long = "🦊".repeat(13);
        for bad in [
            "",
            "a",
            "7",
            "ñ",
            "中",
            "🦊x",
            "🦊 🐻",
            "\u{202e}🦊",
            "\u{200d}",
            "<b>",
            &long,
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
