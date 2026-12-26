#### printf reuses the format while arguments remain
p() { printf "$@"; echo "<$?>"; }
p a 1 2; p '%d' 1 2; p '%d-%s' 1 2 3 4; p '%s%s%s' a b c d; p '%s end' a b; p '%%s' a b; p '%%' a b
p '%s'; p '%d'; p '%b'; p '%c'; p '%c' ''; p '%q'; p '%5s|'; p '%s-%s' a b c; p '%d %s' 1 a b

#### printf width and precision from arguments
p() { printf "$@"; echo "<$?>"; }
p '%*d' 3 42; p '%-*d' 3 42; p '%*d' -3 42; p '%*d'; p '%*d' 0 5; p '%*d' x 42
p '%.*f' 2 3.14159; p '%*.*f' 8 2 3.14159; p '%.*d|' -2 42; p '%.*s' -1 abc

#### printf escapes in the format
p() { printf "$@"; echo "<$?>"; }
p 'a\nb\tc\\d\"e'"\\'f"; p '\a\b\e\f\r\v'; p '\101\1\40\377\400\1000\0101'; p 'a\0b'
p '\x41\x4a\x4\x4142\x25s' a; p 'x\qy'; p 'a\cb'; p 'a\'; p 'a\%sb' x; p '\%d' 5

#### printf unicode escapes in a UTF-8 locale
export LC_ALL=C.UTF-8
printf '\u0041\u00e9\U0001F600\u004\u004141\U0000004141\ud800\U00110000\n'; printf '\u7f\u80\u7ff\u800\uffff\U10000\n'; printf '%b\n' '\u0041\U0001F600'

#### printf reads integers in every base and names a character by its code
printf '[%d]' "'A" "'AB" "'" "' " 0x1F 0XA 017 -017 007 00 +5 ' 5' 0x8; echo $?
printf '[%.3d][%x][%f][%e]' "'A" "'A" "'A" "'A"; echo $?
for v in x 12x 08 09 018 08x -08 0x 0x1Fz 1_0 '5 ' 5.9 '' '0 ' 0.5 0o17; do printf '[%d]' "$v"; echo $?; done
for v in 99999999999999999999 -99999999999999999999 9223372036854775807 -9223372036854775808; do printf '[%d]' "$v"; echo $?; done
for v in 99999999999999999999 -99999999999999999999 18446744073709551615 -1; do printf '[%u]' "$v"; echo $?; done

#### printf integer conversions flags and precision
for v in 0 8 255 -1; do printf '[%i][%o][%x][%X][%#x][%#X][%#o][%#d]\n' $v $v $v $v $v $v $v $v; done
for v in 5 -5 42 -42; do printf '[%+d][% d][%+ d][%05d][%-5d][%5d][%.3d][%5.2d][%05.2d]\n' $v $v $v $v $v $v $v $v $v; done
printf '[%+u][%+o][%+x][%.4x][%#.4o]\n' 5 5 5 255 8
for v in 0 5 -5; do printf '[%.0d][%.0o]\n' $v $v; done
printf '[%ld][%lld][%hd][%hhd][%zd][%jd][%td][%Lg][%lf][%ls]\n' 42 42 42 42 42 42 42 1.5 1.5 ab

#### printf float conversions
for v in 1234.5678 0 -0 -0.000123 0.05 1.5 2.5 3.6 0.25 0.0001 0.00001 1234567 12345678 100.0 1.0e10 inf -inf nan -nan INF Infinity NAN; do
  printf '[%e][%E][%.2e][%.0e][%12.2e][%f][%F][%.2f][%.0f][%.1f][%-8.2f][%g][%G][%.3g][%.0g][%.1g][%#g][%10.3g]\n' $v $v $v $v $v $v $v $v $v $v $v $v $v $v $v $v $v $v
done
printf '[%.2g]\n' 123.456
printf '[%07f][%-7f][%+07e][%07g]\n' inf inf nan -inf

#### printf floats beyond 64 bits
## koa-divergence: koa computes with 64-bit floats, bash with 80-bit ones, so digits after the 17th differ
## koa-stdout: [0.100000000000000005551115123126][12345678901234567168.000000]
## koa-status: 0
printf '[%.30f][%f]\n' 0.1 12345678901234567890

#### printf \x without a digit
## koa-divergence: both print it unchanged, bash also warns
## koa-stdout: a\x
## koa-status: 0
printf 'a\x\n'

#### printf binary integers
## koa-divergence: bash reads 0b101 as 5 through the C library, koa rejects it
## koa-stdout: [0]1
## koa-status: 0
printf '[%d]' 0b101; echo $?

#### printf reads floats in every form
for v in 0x1p3 0X1P3 0x10 1e2 .5 5. +.5 '  5' '5 ' xyz 1e '' 0x 1e999999 1e-999999; do printf '[%f]' "$v"; echo $?; done

#### printf string and character conversions
printf '[%s][%.3s][%.0s][%.s][%10.3s][%-10.3s][%05s]\n' hello abcdefg abc abc abcdefg abcdefg ab
printf '[%c][%c][%5c][%5.1c]\n' ab 65 ab ab
printf '[%.2b][%6b]\n' abcdef ab
printf '[%.3s][%5s][%c]\n' 'héllo' 'é' 'é'

#### printf %b decodes escapes and stops at \c
p() { printf "$@"; echo "<$?>"; }
for v in 'a\nb' 'a\\nb' '\066' '\0101' '\101' '\x41' '\x4' 'a\qb' 'a\eb' '\400' '\1000' '\08' '\7777' '\00101' "a\\'b" 'a\"b' 'x\'; do p '%b' "$v"; done
p '%b' 'x\cy'; p '%b' 'x\cy' %s Z; p '%b\cX%s' a b; p '%10.2b|' 'x\cy'; p '%b' '\c'

#### printf %q quotes what the shell would read otherwise
for v in hello a+b a-b a.b a/b a:b a=b a@b a#b a%b a~b a_b -- 'a b' "a'b" 'a"b' '$HOME' 'a\b' 'a;b' 'a*b' 'a,b' 'a{b}' 'a(b)' 'a`b' 'a<b' 'a|b' 'a&b' 'a[b]' 'a?b' 'a!b' 'a^b' 'a>b' ''; do printf '%q\n' "$v"; done
for v in $'a\nb' $'a\tb' $'a\rb' $'a\ab' $'a\bb' $'a\vb' $'a\fb' $'a\eb' $'a\1b' $'\177' $'a\nb\'c' $'a\nb\\c' $'a\nb`c' $'a\nb$c' $'a\nb"c'; do printf '%q\n' "$v"; done
printf '[%10q][%10q][%-10q][%.2q]\n' ab 'a b' 'a b' abcdef

#### printf rejects an incomplete or unknown conversion
p() { printf "$@"; echo "<$?>"; }
p %; p %z 5; p %5; p %-5; p 'x%zy%s' a b; p 'a%' b
