//! The jamo tables: Unicode's Hangul Compatibility Jamo (U+3131..U+3163) and
//! how they index a syllable.

/// First syllable (U+AC00 가) and the counts that make `S = BASE + (L * 21 + V) * 28 + T`.
pub const BASE: u32 = 0xAC00;
pub const L_COUNT: u32 = 19;
pub const V_COUNT: u32 = 21;
pub const T_COUNT: u32 = 28;

/// The initial consonants, in Unicode's order.
const L: [u32; 19] = [
    0x3131, 0x3132, 0x3134, 0x3137, 0x3138, 0x3139, 0x3141, 0x3142, 0x3143, 0x3145, 0x3146, 0x3147,
    0x3148, 0x3149, 0x314A, 0x314B, 0x314C, 0x314D, 0x314E,
];
/// The final consonants (index 0 is none), in Unicode's order.
const T: [u32; 28] = [
    0, 0x3131, 0x3132, 0x3133, 0x3134, 0x3135, 0x3136, 0x3137, 0x3139, 0x313A, 0x313B, 0x313C,
    0x313D, 0x313E, 0x313F, 0x3140, 0x3141, 0x3142, 0x3144, 0x3145, 0x3146, 0x3147, 0x3148, 0x314A,
    0x314B, 0x314C, 0x314D, 0x314E,
];
/// The vowels are the 21 jamo from U+314F to U+3163, in Unicode's order.
const V_FIRST: u32 = 0x314F;

pub fn is_consonant(c: char) -> bool {
    matches!(u32::from(c), 0x3131..=0x314E)
}

pub fn is_vowel(c: char) -> bool {
    matches!(u32::from(c), 0x314F..=0x3163)
}

pub fn l_index(c: char) -> Option<u32> {
    L.iter().position(|&x| x == u32::from(c)).map(|i| i as u32)
}

pub fn v_index(c: char) -> Option<u32> {
    is_vowel(c).then(|| u32::from(c) - V_FIRST)
}

/// A single final consonant's index (1..=27).
pub fn t_index(c: char) -> Option<u32> {
    T.iter()
        .skip(1)
        .position(|&x| x == u32::from(c))
        .map(|i| i as u32 + 1)
}

/// Two vowels typed in turn that make one: ㅗ+ㅏ=ㅘ and the rest.
pub fn compound_vowel(a: char, b: char) -> Option<char> {
    let c = match (a, b) {
        ('ㅗ', 'ㅏ') => 'ㅘ',
        ('ㅗ', 'ㅐ') => 'ㅙ',
        ('ㅗ', 'ㅣ') => 'ㅚ',
        ('ㅜ', 'ㅓ') => 'ㅝ',
        ('ㅜ', 'ㅔ') => 'ㅞ',
        ('ㅜ', 'ㅣ') => 'ㅟ',
        ('ㅡ', 'ㅣ') => 'ㅢ',
        _ => return None,
    };
    Some(c)
}

/// Two final consonants typed in turn that make one: ㄱ+ㅅ=ㄳ and the rest.
pub fn double_final(a: char, b: char) -> Option<char> {
    let c = match (a, b) {
        ('ㄱ', 'ㅅ') => 'ㄳ',
        ('ㄴ', 'ㅈ') => 'ㄵ',
        ('ㄴ', 'ㅎ') => 'ㄶ',
        ('ㄹ', 'ㄱ') => 'ㄺ',
        ('ㄹ', 'ㅁ') => 'ㄻ',
        ('ㄹ', 'ㅂ') => 'ㄼ',
        ('ㄹ', 'ㅅ') => 'ㄽ',
        ('ㄹ', 'ㅌ') => 'ㄾ',
        ('ㄹ', 'ㅍ') => 'ㄿ',
        ('ㄹ', 'ㅎ') => 'ㅀ',
        ('ㅂ', 'ㅅ') => 'ㅄ',
        _ => return None,
    };
    Some(c)
}

/// The syllable for an initial, a vowel (compound already made) and a final
/// (`None` for no final; a double already made).
pub fn syllable(l: char, v: char, t: Option<char>) -> Option<char> {
    let (l, v) = (l_index(l)?, v_index(v)?);
    let t = match t {
        None => 0,
        Some(t) => t_index(t)?,
    };
    char::from_u32(BASE + (l * V_COUNT + v) * T_COUNT + t)
}

/// A letter key of the 2-set layout: the jamo, and its shifted form where it
/// has one (the five tense consonants and the two ㅐ ㅔ vowels' own).
pub fn key_jamo(key: char, shift: bool) -> Option<char> {
    let upper = key.is_ascii_uppercase();
    let shift = shift || upper;
    let k = key.to_ascii_lowercase();
    let (plain, shifted) = match k {
        'q' => ('ㅂ', 'ㅃ'),
        'w' => ('ㅈ', 'ㅉ'),
        'e' => ('ㄷ', 'ㄸ'),
        'r' => ('ㄱ', 'ㄲ'),
        't' => ('ㅅ', 'ㅆ'),
        'y' => ('ㅛ', 'ㅛ'),
        'u' => ('ㅕ', 'ㅕ'),
        'i' => ('ㅑ', 'ㅑ'),
        'o' => ('ㅐ', 'ㅒ'),
        'p' => ('ㅔ', 'ㅖ'),
        'a' => ('ㅁ', 'ㅁ'),
        's' => ('ㄴ', 'ㄴ'),
        'd' => ('ㅇ', 'ㅇ'),
        'f' => ('ㄹ', 'ㄹ'),
        'g' => ('ㅎ', 'ㅎ'),
        'h' => ('ㅗ', 'ㅗ'),
        'j' => ('ㅓ', 'ㅓ'),
        'k' => ('ㅏ', 'ㅏ'),
        'l' => ('ㅣ', 'ㅣ'),
        'z' => ('ㅋ', 'ㅋ'),
        'x' => ('ㅌ', 'ㅌ'),
        'c' => ('ㅊ', 'ㅊ'),
        'v' => ('ㅍ', 'ㅍ'),
        'b' => ('ㅠ', 'ㅠ'),
        'n' => ('ㅜ', 'ㅜ'),
        'm' => ('ㅡ', 'ㅡ'),
        _ => return None,
    };
    Some(if shift { shifted } else { plain })
}
