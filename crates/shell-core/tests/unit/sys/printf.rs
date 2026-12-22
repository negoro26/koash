use super::*;

fn run(fmt: &str, args: &[&str]) -> Printed {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    format(fmt, &owned, Clock::default())
}

fn t(fmt: &str, args: &[&str], want: &str) {
    let r = run(fmt, args);
    assert!(
        r.errors.is_empty() && !r.stop,
        "fmt={fmt:?} args={args:?} errors={:?} stop={}",
        r.errors,
        r.stop
    );
    assert_eq!(
        String::from_utf8_lossy(&r.bytes),
        want,
        "fmt={fmt:?} args={args:?}"
    );
}

fn tb(fmt: &str, args: &[&str], want: &[u8]) {
    let r = run(fmt, args);
    assert!(
        r.errors.is_empty() && !r.stop,
        "fmt={fmt:?} args={args:?} errors={:?} stop={}",
        r.errors,
        r.stop
    );
    assert_eq!(r.bytes, want, "fmt={fmt:?} args={args:?}");
}

fn terr(fmt: &str, args: &[&str], want_err: &str, want: &str, want_stop: bool) {
    let r = run(fmt, args);
    assert_eq!(
        r.errors,
        vec![want_err.to_string()],
        "fmt={fmt:?} args={args:?}"
    );
    assert_eq!(r.stop, want_stop, "fmt={fmt:?} args={args:?}");
    assert_eq!(
        String::from_utf8_lossy(&r.bytes),
        want,
        "fmt={fmt:?} args={args:?}"
    );
}

#[test]
fn reuse_at_least_once() {
    t("a", &["1", "2"], "a");
    t("%d", &["1", "2"], "12");
    t("%d-%s", &["1", "2", "3", "4"], "1-23-4");
    t("%s%s", &["a", "b", "c"], "abc");
    t("x%s", &["a"], "xa");
    t("%s!", &["a", "b", "c"], "a!b!c!");
    t("%s end", &["a", "b"], "a endb end");
    t("%s%s%s", &["a", "b", "c", "d"], "abcd");
    t("%%s", &["a", "b"], "%s");
    t("%%", &["a", "b"], "%");
}

#[test]
fn reuse_missing_args() {
    t("%s", &[], "");
    t("%d", &[], "0");
    t("%s-%s", &["a", "b", "c"], "a-bc-");
    t("%s-%s", &["a", "b", "c", "d"], "a-bc-d");
    t("%3d%3d", &["1", "2"], "  1  2");
    terr(
        "%d %s",
        &["1", "a", "b"],
        "printf: b: invalid number",
        "1 a0 ",
        false,
    );
}

#[test]
fn star_width_and_precision() {
    t("%*d", &["3", "42"], " 42");
    t("%-*d", &["3", "42"], "42 ");
    t("%.*f", &["2", "3.14159"], "3.14");
    t("%*.*f", &["8", "2", "3.14159"], "    3.14");
    t("%*d", &["-3", "42"], "42 ");
    t("%*d", &[], "0");
    t("%*d", &["0", "5"], "5");
    terr(
        "%*d",
        &["x", "42"],
        "printf: x: invalid number",
        "42",
        false,
    );
}

#[test]
fn format_escapes_basic() {
    tb("a\\nb\\tc\\\\d\\\"e\\'f", &[], b"a\nb\tc\\d\"e'f");
    tb("\\a\\b\\e\\f\\r\\v", &[], b"\x07\x08\x1b\x0c\x0d\x0b");
    t("\\101\\1\\40", &[], "A\x01 ");
    tb("\\377", &[], &[0xFF]);
    tb("\\400", &[], &[0x00]);
    t("\\x41\\x4a", &[], "AJ");
    tb("\\x4", &[], &[0x04]);
    t("\\x4142", &[], "A42");
    tb("\\u0041\\u00e9", &[], b"A\xC3\xA9");
    tb("\\U0001F600", &[], b"\xF0\x9F\x98\x80");
    tb("\\u004", &[], &[0x04]);
    t("\\u004141", &[], "A41");
    t("\\U0000004141", &[], "A41");
    tb("\\ud800", &[], &[0xED, 0xA0, 0x80]);
    tb("\\U00110000", &[], b"\xF4\x90\x80\x80");
    tb("\\1000", &[], b"@0");
    tb("a\\0b", &[], b"a\x00b");
}

#[test]
fn format_escapes_unknown_and_c() {
    t("x\\qy", &[], "x\\qy");
    t("a\\cb", &[], "a\\cb");
    t("a\\", &[], "a\\");
    t("a\\%sb", &["x"], "a\\xb");
    t("\\%d", &["5"], "\\5");
    t("\\x25s", &["a"], "%s");
}

#[test]
fn int_char_codes() {
    t("%d", &["'A"], "65");
    t("%d", &["'AB"], "65");
    t("%d", &["'a"], "97");
    t("%d", &["'"], "0");
    t("%d", &["'é"], "233");
    t("%d", &["' "], "32");
    t("%.3d", &["'A"], "065");
    t("%x", &["'A"], "41");
    t("%f", &["'A"], "65.000000");
    t("%e", &["'A"], "6.500000e+01");
}

#[test]
fn int_bases() {
    t("%d", &["0x1F"], "31");
    t("%d", &["0XA"], "10");
    t("%d", &["017"], "15");
    t("%d", &["-017"], "-15");
    t("%d", &["007"], "7");
    t("%d", &["00"], "0");
    t("%d", &["+5"], "5");
    t("%d", &[" 5"], "5");
    t("%d", &["0x8"], "8");
}

#[test]
fn int_invalid() {
    terr("%d", &["x"], "printf: x: invalid number", "0", false);
    terr("%d", &["12x"], "printf: 12x: invalid number", "12", false);
    terr(
        "%d",
        &["08"],
        "printf: 08: invalid octal number",
        "0",
        false,
    );
    terr(
        "%d",
        &["09"],
        "printf: 09: invalid octal number",
        "0",
        false,
    );
    terr(
        "%d",
        &["018"],
        "printf: 018: invalid octal number",
        "1",
        false,
    );
    terr(
        "%d",
        &["08x"],
        "printf: 08x: invalid octal number",
        "0",
        false,
    );
    terr("%d", &["-08"], "printf: -08: invalid number", "0", false);
    terr("%d", &["0x"], "printf: 0x: invalid hex number", "0", false);
    terr(
        "%d",
        &["0x1Fz"],
        "printf: 0x1Fz: invalid hex number",
        "31",
        false,
    );
    terr(
        "%d",
        &["0b101"],
        "printf: 0b101: invalid number",
        "0",
        false,
    );
    terr("%d", &["1_0"], "printf: 1_0: invalid number", "1", false);
    terr("%d", &["5 "], "printf: 5 : invalid number", "5", false);
    terr("%d", &["5.9"], "printf: 5.9: invalid number", "5", false);
    terr("%d", &[""], "printf: : invalid number", "0", false);
    terr("%d", &["0 "], "printf: 0 : invalid number", "0", false);
    terr("%d", &["0.5"], "printf: 0.5: invalid number", "0", false);
    terr("%d", &["0o17"], "printf: 0o17: invalid number", "0", false);
}

#[test]
fn int_overflow() {
    terr(
        "%d",
        &["99999999999999999999"],
        "printf: 99999999999999999999: Result too large",
        "9223372036854775807",
        false,
    );
    terr(
        "%d",
        &["-99999999999999999999"],
        "printf: -99999999999999999999: Result too large",
        "-9223372036854775808",
        false,
    );
    terr(
        "%u",
        &["99999999999999999999"],
        "printf: 99999999999999999999: Result too large",
        "18446744073709551615",
        false,
    );
    terr(
        "%u",
        &["-99999999999999999999"],
        "printf: -99999999999999999999: Result too large",
        "18446744073709551615",
        false,
    );
    t("%d", &["9223372036854775807"], "9223372036854775807");
    t("%d", &["-9223372036854775808"], "-9223372036854775808");
    t("%u", &["18446744073709551615"], "18446744073709551615");
}

#[test]
fn int_unsigned_wrap() {
    t("%u", &["-1"], "18446744073709551615");
    t("%o", &["-1"], "1777777777777777777777");
    t("%x", &["-1"], "ffffffffffffffff");
}

#[test]
fn int_conversions() {
    t("%i", &["42"], "42");
    t("%o", &["8"], "10");
    t("%x", &["255"], "ff");
    t("%X", &["255"], "FF");
    t("%#x", &["255"], "0xff");
    t("%#X", &["255"], "0XFF");
    t("%#o", &["8"], "010");
    t("%#d", &["8"], "8");
    t("%#o", &["0"], "0");
    t("%#x", &["0"], "0");
    t("%x", &["0"], "0");
    t("%o", &["0"], "0");
}

#[test]
fn int_flags() {
    t("%+d", &["5"], "+5");
    t("%+d", &["-5"], "-5");
    t("% d", &["5"], " 5");
    t("% d", &["-5"], "-5");
    t("%+ d", &["5"], "+5");
    t("%+ d", &["-5"], "-5");
    t("%05d", &["42"], "00042");
    t("%05d", &["-42"], "-0042");
    t("%-5d|", &["42"], "42   |");
    t("%5d|", &["42"], "   42|");
    t("%5d|", &["-42"], "  -42|");
    t("%+u", &["5"], "5");
    t("%+o", &["5"], "5");
    t("%+x", &["5"], "5");
}

#[test]
fn int_precision() {
    t("%.3d", &["42"], "042");
    t("%.3d", &["-42"], "-042");
    t("%.0d", &["0"], "");
    t("%.0d", &["5"], "5");
    t("%.0d", &["-5"], "-5");
    t("%5.2d|", &["42"], "   42|");
    t("%05.2d|", &["42"], "   42|");
    t("%.4x|", &["255"], "00ff|");
    t("%#.4o|", &["8"], "0010|");
    t("%.0o|", &["0"], "|");
}

#[test]
fn int_length_modifiers() {
    t("%ld", &["42"], "42");
    t("%lld", &["42"], "42");
    t("%hd", &["42"], "42");
    t("%hhd", &["42"], "42");
    t("%zd", &["42"], "42");
    t("%jd", &["42"], "42");
    t("%td", &["42"], "42");
    t("%Lg", &["1.5"], "1.5");
    t("%lf", &["1.5"], "1.500000");
    t("%ls", &["ab"], "ab");
}

#[test]
fn float_e() {
    t("%e", &["1234.5678"], "1.234568e+03");
    t("%E", &["1234.5678"], "1.234568E+03");
    t("%e", &["0"], "0.000000e+00");
    t("%e", &["-0.000123"], "-1.230000e-04");
    t("%.2e", &["1234.5678"], "1.23e+03");
    t("%.0e", &["1234.5678"], "1e+03");
    t("%12.2e|", &["1.5"], "    1.50e+00|");
    t("%.1e", &["0.05"], "5.0e-02");
    t("%e", &["1"], "1.000000e+00");
    t("%e", &["-inf"], "-inf");
}

#[test]
fn float_f() {
    t("%f", &["1234.5678"], "1234.567800");
    t("%.2f", &["3.14159"], "3.14");
    t("%.0f", &["3.6"], "4");
    t("%.0f", &["2.5"], "2");
    t("%.1f", &["0.25"], "0.2");
    t("%8.2f|", &["3.14159"], "    3.14|");
    t("%-8.2f|", &["3.14159"], "3.14    |");
    t("%f", &["0"], "0.000000");
    t("%f", &["-0"], "-0.000000");
    t("%f", &["-0.0"], "-0.000000");
    t(
        "%f",
        &["12345678901234567890"],
        "12345678901234567168.000000",
    );
    t("%.30f", &["0.1"], "0.100000000000000005551115123126");
    t("%.-2f|", &["1.5"], "1.500000|");
}

#[test]
fn float_inf_nan() {
    t("%f", &["inf"], "inf");
    t("%f", &["nan"], "nan");
    t("%F", &["inf"], "INF");
    t("%F", &["nan"], "NAN");
    t("%E", &["inf"], "INF");
    t("%E", &["nan"], "NAN");
    t("%g", &["inf"], "inf");
    t("%g", &["nan"], "nan");
    t("%G", &["inf"], "INF");
    t("%G", &["nan"], "NAN");
    t("%f", &["INF"], "inf");
    t("%f", &["Infinity"], "inf");
    t("%f", &["NAN"], "nan");
    t("%f", &["-nan"], "-nan");
}

#[test]
fn float_g() {
    t("%g", &["1234.5678"], "1234.57");
    t("%g", &["0.0001"], "0.0001");
    t("%g", &["0.00001"], "1e-05");
    t("%g", &["1234567"], "1.23457e+06");
    t("%g", &["12345678"], "1.23457e+07");
    t("%g", &["1.500"], "1.5");
    t("%.3g", &["1234.5678"], "1.23e+03");
    t("%.0g", &["1.5"], "2");
    t("%.1g", &["1234.5"], "1e+03");
    t("%G", &["12345678"], "1.23457E+07");
    t("%g", &["-0.00001"], "-1e-05");
    t("%#g", &["1.0"], "1.00000");
    t("%#g", &["1.5"], "1.50000");
    t("%.1g", &["0"], "0");
    t("%g", &["100.0"], "100");
    t("%g", &["0.5"], "0.5");
    t("%.2g", &["0.0001"], "0.0001");
    t("%.2g", &["123.456"], "1.2e+02");
    t("%g", &["1.0e10"], "1e+10");
    t("%10.3g|", &["1.5"], "       1.5|");
}

#[test]
fn float_parse_forms() {
    t("%f", &["0x1p3"], "8.000000");
    t("%f", &["0X1P3"], "8.000000");
    t("%f", &["0x10"], "16.000000");
    t("%f", &["1e2"], "100.000000");
    t("%f", &[".5"], "0.500000");
    t("%f", &["5."], "5.000000");
    t("%f", &["+.5"], "0.500000");
    t("%f", &["  5"], "5.000000");
    terr(
        "%f",
        &["5 "],
        "printf: 5 : invalid number",
        "5.000000",
        false,
    );
    terr(
        "%f",
        &["xyz"],
        "printf: xyz: invalid number",
        "0.000000",
        false,
    );
    terr(
        "%f",
        &["1e"],
        "printf: 1e: invalid number",
        "1.000000",
        false,
    );
    terr("%f", &[""], "printf: : invalid number", "0.000000", false);
    terr(
        "%f",
        &["0x"],
        "printf: 0x: invalid hex number",
        "0.000000",
        false,
    );
    terr(
        "%f",
        &["1e999999"],
        "printf: 1e999999: Result too large",
        "inf",
        false,
    );
    terr(
        "%f",
        &["1e-999999"],
        "printf: 1e-999999: Result too large",
        "0.000000",
        false,
    );
    t("%.*d|", &["-2", "42"], "42|");
}

#[test]
fn string_conv() {
    t("%s", &["hello"], "hello");
    t("%.3s", &["abcdefg"], "abc");
    t("%.0s", &["abc"], "");
    t("%.*s", &["-1", "abc"], "abc");
    t("%.s|", &["abc"], "|");
    t("%10.3s|", &["abcdefg"], "       abc|");
    t("%-10.3s|", &["abcdefg"], "abc       |");
    t("%05s|", &["ab"], "   ab|");
    t("%5s|", &[], "     |");
    t("[%s]", &[""], "[]");
    t("%s", &[], "");
}

#[test]
fn string_multibyte_is_bytes() {
    tb("%.3s", &["héllo"], b"h\xC3\xA9");
    tb("%5s|", &["é"], b"   \xC3\xA9|");
    t("%c", &["héllo"], "h");
    tb("%c", &["é"], &[0xC3]);
}

#[test]
fn char_conv() {
    t("%c", &["ab"], "a");
    t("%c", &["65"], "6");
    tb("%c", &[], &[0x00]);
    tb("%c", &[""], &[0x00]);
    t("%5c|", &["ab"], "    a|");
    t("%5.1c|", &["ab"], "    a|");
}

#[test]
fn b_conv() {
    t("%b", &["a\\nb"], "a\nb");
    t("%b", &["a\\\\nb"], "a\\nb");
    t("%b", &["\\066"], "6");
    t("%b", &["\\0101"], "A");
    t("%b", &["\\101"], "A");
    t("%b", &["\\x41"], "A");
    tb("%b", &["\\x4"], &[0x04]);
    t("%b", &["\\u0041"], "A");
    t("%b", &["a\\qb"], "a\\qb");
    tb("%b", &["a\\eb"], b"a\x1bb");
    tb("%b", &["\\400"], &[0x00]);
    t("%b", &["\\1000"], "@0");
    tb("%b", &["\\08"], &[0x00, b'8']);
    tb("%b", &["\\7777"], &[0xFF, b'7']);
    tb("%b", &["\\00101"], &[0x08, b'1']);
    tb("%b", &["a\\'b"], b"a\\'b");
    tb("%b", &["a\\\"b"], b"a\\\"b");
    t("%.2b|", &["abcdef"], "ab|");
    t("%6b|", &["ab"], "    ab|");
    t("%b", &[], "");
}

#[test]
fn b_conv_stop() {
    let r = run("%b", &["x\\cy"]);
    assert_eq!(String::from_utf8_lossy(&r.bytes), "x");
    assert!(r.stop);
    assert!(r.errors.is_empty());
    let r = run("%b", &["x\\cy", "%s", "Z"]);
    assert_eq!(String::from_utf8_lossy(&r.bytes), "x");
    assert!(r.stop);
    let r = run("%b\\cX%s", &["a", "b"]);
    assert_eq!(String::from_utf8_lossy(&r.bytes), "a\\cXb");
    assert!(!r.stop);
    let r = run("%10.2b|", &["x\\cy"]);
    assert_eq!(String::from_utf8_lossy(&r.bytes), "         x");
    assert!(r.stop);
}

#[test]
fn q_simple_strings() {
    t("%q", &["hello"], "hello");
    t("%q", &["a+b"], "a+b");
    t("%q", &["a-b"], "a-b");
    t("%q", &["a.b"], "a.b");
    t("%q", &["a/b"], "a/b");
    t("%q", &["a:b"], "a:b");
    t("%q", &["a=b"], "a=b");
    t("%q", &["a@b"], "a@b");
    t("%q", &["a#b"], "a#b");
    t("%q", &["a%b"], "a%b");
    t("%q", &["a~b"], "a~b");
    t("%q", &["a_b"], "a_b");
    t("%q", &["--"], "--");
    t("%q", &["héllo"], "héllo");
    t("%q", &["中"], "中");
}

#[test]
fn q_backslash_form() {
    t("%q", &["hello world"], "hello\\ world");
    t("%q", &["a b"], "a\\ b");
    t("%q", &["a'b"], "a\\'b");
    t("%q", &["a\"b"], "a\\\"b");
    t("%q", &["$HOME"], "\\$HOME");
    t("%q", &["a\\b"], "a\\\\b");
    t("%q", &["a;b"], "a\\;b");
    t("%q", &["a*b"], "a\\*b");
    t("%q", &["a,b"], "a\\,b");
    t("%q", &["a{b}"], "a\\{b\\}");
    t("%q", &["a(b)"], "a\\(b\\)");
    t("%q", &["a`b"], "a\\`b");
    t("%q", &["a<b"], "a\\<b");
    t("%q", &["a|b"], "a\\|b");
    t("%q", &["a&b"], "a\\&b");
    t("%q", &["a}b"], "a\\}b");
    t("%q", &["a[b]"], "a\\[b\\]");
    t("%q", &["a?b"], "a\\?b");
    t("%q", &["a!b"], "a\\!b");
    t("%q", &["a^b"], "a\\^b");
    t("%q", &["a>b"], "a\\>b");
}

#[test]
fn q_dollar_form() {
    t("%q", &["a\nb"], "$'a\\nb'");
    t("%q", &["a\tb"], "$'a\\tb'");
    t("%q", &["a\rb"], "$'a\\rb'");
    t("%q", &["a\u{7}b"], "$'a\\ab'");
    t("%q", &["a\u{8}b"], "$'a\\bb'");
    t("%q", &["a\u{b}b"], "$'a\\vb'");
    t("%q", &["a\u{c}b"], "$'a\\fb'");
    t("%q", &["a\u{1b}b"], "$'a\\Eb'");
    t("%q", &["a\u{1}b"], "$'a\\001b'");
    t("%q", &["\u{7f}"], "$'\\177'");
    t("%q", &["\u{85}"], "$'\\302\\205'");
    t("%q", &["a\nb'c"], "$'a\\nb\\'c'");
    t("%q", &["a\nb\\c"], "$'a\\nb\\\\c'");
    t("%q", &["a\nb`c"], "$'a\\nb`c'");
    t("%q", &["a\nb$c"], "$'a\\nb$c'");
    t("%q", &["a\nb\"c"], "$'a\\nb\"c'");
    t("%q", &[""], "''");
    t("%q", &[], "''");
}

#[test]
fn q_width_precision() {
    t("%10q|", &["ab"], "        ab|");
    t("%10q|", &["a b"], "      a\\ b|");
    t("%-10q|", &["a b"], "a\\ b      |");
    t("%.2q|", &["abcdef"], "ab|");
}

#[test]
fn format_errors() {
    let r = run("%", &[]);
    assert_eq!(r.bytes, Vec::<u8>::new());
    assert_eq!(
        r.errors,
        vec!["printf: `%': missing format character".to_string()]
    );
    assert!(r.stop);
    let r = run("%z", &["5"]);
    assert_eq!(
        r.errors,
        vec!["printf: `%z': missing format character".to_string()]
    );
    assert!(r.stop);
    let r = run("%5", &[]);
    assert_eq!(
        r.errors,
        vec!["printf: `%5': missing format character".to_string()]
    );
    assert!(r.stop);
    let r = run("%-5", &[]);
    assert_eq!(
        r.errors,
        vec!["printf: `%-5': missing format character".to_string()]
    );
    assert!(r.stop);
    terr(
        "x%zy%s",
        &["a", "b"],
        "printf: `y': invalid format character",
        "x",
        true,
    );
    terr(
        "a%",
        &["b"],
        "printf: `%': missing format character",
        "a",
        true,
    );
}

#[test]
fn decode_escapes_format_mode() {
    assert_eq!(decode_escapes("a\\nb", false), (b"a\nb".to_vec(), false));
    assert_eq!(decode_escapes("\\101", false), (b"A".to_vec(), false));
    assert_eq!(decode_escapes("\\0101", false), (vec![8, b'1'], false));
    assert_eq!(
        decode_escapes("\\377\\400", false),
        (vec![0xFF, 0x00], false)
    );
    assert_eq!(
        decode_escapes("\\x41\\x4", false),
        (vec![0x41, 0x04], false)
    );
    assert_eq!(decode_escapes("\\x", false), (b"\\x".to_vec(), false));
    assert_eq!(
        decode_escapes("\\u00e9", false),
        (b"\xC3\xA9".to_vec(), false)
    );
    assert_eq!(
        decode_escapes("\\U0001F600", false),
        (b"\xF0\x9F\x98\x80".to_vec(), false)
    );
    assert_eq!(
        decode_escapes("\\ud800", false),
        (vec![0xED, 0xA0, 0x80], false)
    );
    assert_eq!(decode_escapes("\\q", false), (b"\\q".to_vec(), false));
    assert_eq!(decode_escapes("\\\"", false), (b"\"".to_vec(), false));
    assert_eq!(decode_escapes("\\'", false), (b"'".to_vec(), false));
    assert_eq!(
        decode_escapes("trailing\\", false),
        (b"trailing\\".to_vec(), false)
    );
    assert_eq!(decode_escapes("", false), (Vec::new(), false));
}

#[test]
fn decode_escapes_b_mode() {
    assert_eq!(decode_escapes("a\\nb", true), (b"a\nb".to_vec(), false));
    assert_eq!(decode_escapes("\\066", true), (b"6".to_vec(), false));
    assert_eq!(decode_escapes("\\0101", true), (b"A".to_vec(), false));
    assert_eq!(decode_escapes("\\101", true), (b"A".to_vec(), false));
    assert_eq!(decode_escapes("\\400", true), (vec![0x00], false));
    assert_eq!(decode_escapes("\\08", true), (vec![0x00, b'8'], false));
    assert_eq!(decode_escapes("x\\cy", true), (b"x".to_vec(), true));
    assert_eq!(decode_escapes("\\c", true), (Vec::new(), true));
    assert_eq!(decode_escapes("x\\cy", false), (b"x\\cy".to_vec(), false));
    assert_eq!(decode_escapes("\\\"", true), (b"\\\"".to_vec(), false));
    assert_eq!(decode_escapes("\\x41", true), (b"A".to_vec(), false));
    assert_eq!(decode_escapes("\\u0041", true), (b"A".to_vec(), false));
    assert_eq!(
        decode_escapes("\\U0001F600", true),
        (b"\xF0\x9F\x98\x80".to_vec(), false)
    );
    assert_eq!(decode_escapes("plain", true), (b"plain".to_vec(), false));
}

#[test]
fn widths_precisions_and_totals_over_the_output_cap_are_refused() {
    let over = format!("printf: output over the limit of {OUTPUT_CAP} bytes");
    for (fmt, args) in [
        ("%.*f", vec!["99999999999", "1"]),
        ("%.*d", vec!["99999999999", "1"]),
        ("%*s", vec!["99999999999", "a"]),
        ("%99999999999s", vec!["a"]),
        ("%33554432s%33554432s%1s", vec!["a", "b", "c"]),
    ] {
        let printed = run(fmt, &args);
        assert_eq!(printed.errors, std::slice::from_ref(&over), "{fmt}");
        assert!(printed.stop && printed.bytes.len() <= OUTPUT_CAP, "{fmt}");
    }
    assert_eq!(
        run("%33554432s%33554432s", &["a", "b"]).bytes.len(),
        OUTPUT_CAP
    );
}

#[test]
fn precision_beyond_the_formatter_limit_pads_the_exact_expansion_with_zeros() {
    let long = |fmt: &str, arg: &str| String::from_utf8(run(fmt, &[arg]).bytes).unwrap();
    let wide = long("%.70000f", "1");
    assert_eq!(wide.len(), 70_002);
    assert!(wide.starts_with("1.0") && wide.ends_with('0'));
    let tenth = long("%.70000f", "0.1");
    assert!(tenth.starts_with("0.1000000000000000055511151231257827"));
    assert_eq!(tenth.len(), 70_002);
    assert_eq!(
        long("%.70000f", "0.1"),
        format!("{}{}", &tenth[..1102], "0".repeat(70_000 - 1100))
    );
    let sci = long("%.70000e", "1");
    assert_eq!(sci.len(), 70_006);
    assert!(sci.ends_with("0e+00"));
    assert_eq!(long("%.70000g", "1"), "1");
    assert_eq!(long("%#.70000g", "1").len(), 70_001);
}
