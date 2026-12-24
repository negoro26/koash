#!/usr/bin/env python3
import argparse
import hashlib
import json
import os
import pathlib
import random
import re
import shutil
import signal
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

from harness_proc import case_dir

TIMEOUT = 5
CONFIRMATIONS = 3
ENV = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC"}
INVALID = re.compile(rb"syntax error near|syntax error: unexpected|unexpected EOF|here-document at line|unexpected token|unterminated|unmatched|conditional|unexpected argument")
ARITH_PARSE = re.compile(rb"non-variable|expression expected|invalid arithmetic base|bad substitution|operand expected|arithmetic syntax error|syntax error in expression|invalid arithmetic operator|invalid number|value too great|invalid base|missing `\)|attempted assignment to non-variable|`:' expected")
CORE_REASONS = {"stdout differs", "exit status differs", "koa panics", "koa hangs"}
NOTICE = re.compile(rb"^koa: \S+: '[^']*' is not built in, running .*\n", re.MULTILINE)
PANIC = re.compile(rb"panicked|RUST_BACKTRACE|stack overflow")

PREAMBLE = [
    "a=hello",
    "b='x y  z'",
    "e=''",
    "n=42",
    "p=/usr/local/lib/file.tar.gz",
    "w=' lead and trail '",
    "q='a*b?c[d]'",
    "s='Hello World'",
    "l='a:b::c:'",
    "x=3 y=5 i=0",
    "arr=(one 'two words' three '' five)",
    "touch a.txt b.txt c.log 'sp ace.txt'",
]
FLAGS = ["", "", "", "set -e", "set -u", "set -eu", "set -o pipefail", "set -euo pipefail", "set -eo pipefail"]
VARS = ["a", "b", "e", "n", "p", "w", "q", "s", "l", "u", "a", "b", "p", "s"]
ARR = ["arr", "arr", "arr", "emp", "nope"]
PAT_ATOMS = [
    "*", "*", "?", "l", "o", "x", " ", ".", ":", "h", "e", "a", "t", "hel", "lo", "file", "2", "4",
    "[a-m]", "[!a-m]", "[[:alpha:]]", "[[:space:]]", "[xyz]", "\\*", "'*'", '"?"', "[a-]", "[]x]", "$e", "$q", '"$q"',
]
WORD_ATOMS = [
    "dflt", "X", "-", "", "'s q'", '"d $a"', "$b", "${a}x", "$(echo cmd)", "$((1+2))", '"$e"', "\\$a", "$n", "'*'", '"$@"',
    "_", "..", "A B",
]
LITERALS = ["0", "1", "2", "3", "7", "8", "9", "10", "13", "16", "31", "32", "63", "64", "100", "255", "256", "1000"]
EDGE_LITERALS = [
    "9223372036854775807", "0x7fffffffffffffff", "0xff", "0XA", "0x0", "017", "010", "08", "2#1010", "8#17", "16#FF", "36#zz",
    "62#Zz", "2#0", "0x1F", "00", "1#1", "10#09", "9223372036854775808", "0xffffffffffffffff",
]
BINOPS = ["+", "-", "*", "/", "%", "**", "<<", ">>", "<", "<=", ">", ">=", "==", "!=", "&", "^", "|", "&&", "||"]
ASSIGN_OPS = ["=", "+=", "-=", "*=", "/=", "%=", "<<=", ">>=", "&=", "^=", "|="]
UNOPS = ["-", "+", "!", "~"]
ARITH_VARS = ["x", "y", "i", "n", "e", "u"]


def pick(r, seq):
    return r.choice(seq)


def chance(r, p):
    return r.random() < p


def pat(r, slash=False):
    parts = []
    for _ in range(r.randint(1, 3)):
        atom = pick(r, PAT_ATOMS)
        parts.append(atom)
    out = "".join(parts)
    if slash and chance(r, 0.15):
        out += "\\/"
    elif not slash and chance(r, 0.2):
        out += "/"
    return out


def word(r):
    return "".join(pick(r, WORD_ATOMS) for _ in range(r.randint(1, 2)))


def arith_atom(r):
    k = r.random()
    if k < 0.40:
        return pick(r, LITERALS)
    if k < 0.50:
        return pick(r, EDGE_LITERALS)
    if k < 0.75:
        v = pick(r, ARITH_VARS)
        if v in ("e", "u"):
            return v
        return pick(r, [v, v, v, "$" + v, "${" + v + "}"])
    if k < 0.85:
        v = pick(r, ["x", "y", "i"])
        return pick(r, [v + "++", v + "--", "++" + v, "--" + v])
    return pick(r, ["a", "b", "s", "q", "w"]) if chance(r, 0.15) else pick(r, LITERALS)


def arith(r, d=0, allow_assign=True):
    if d >= 3 or chance(r, 0.22):
        return arith_atom(r)
    k = r.random()
    if k < 0.52:
        op = pick(r, BINOPS)
        left = arith(r, d + 1, allow_assign)
        if op in ("/", "%"):
            right = pick(r, ["3", "7", "2", "5", "n", "(1+1)"])
        elif op in ("<<", ">>"):
            right = pick(r, ["0", "1", "2", "3", "5", "8", "31"])
        elif op == "**":
            right = pick(r, ["0", "1", "2", "3", "5", "10", "40", "63", "64", "70"])
        else:
            right = arith(r, d + 1, allow_assign)
        sep = " " if chance(r, 0.7) or not (right[:1].isalnum() or right[:1] in "($") else ""
        return f"{left}{sep}{op}{sep}{right}"
    if k < 0.62:
        return f"{pick(r, UNOPS)}{arith(r, d + 1, allow_assign)}"
    if k < 0.74:
        return f"({arith(r, d + 1, allow_assign)})"
    if k < 0.84:
        return f"{arith(r, d + 1, allow_assign)} ? {arith(r, d + 1, allow_assign)} : {arith(r, d + 1, allow_assign)}"
    if k < 0.90 and allow_assign:
        v = pick(r, ["x", "y", "i", "v"])
        op = pick(r, ASSIGN_OPS)
        right = pick(r, ["3", "7", "2"]) if op in ("/=", "%=", "<<=", ">>=") else arith(r, d + 1, allow_assign)
        return f"{v} {op} {right}"
    if k < 0.95:
        return f"{arith(r, d + 1, allow_assign)}, {arith(r, d + 1, allow_assign)}"
    return f"{pick(r, ['x', 'y'])} = {arith(r, d + 1, allow_assign)}"


SHOW = 'echo "x=$x y=$y i=$i v=${v-}"'


def u_arith_echo(r):
    return f'echo "$(({arith(r)}))"; {SHOW}'


def u_arith_cmd(r):
    return f"(( {arith(r)} )); echo \"rc=$?\"; {SHOW}"


def u_arith_if(r):
    return f"if (( {arith(r)} )); then echo yes; else echo no; fi"


def u_arith_assign(r):
    return f'v=$(({arith(r)})); echo "v=$v"; {SHOW}'


def u_arith_let(r):
    return f"let 'v = {arith(r)}'; echo \"rc=$? v=${{v-}}\"; {SHOW}"


def u_arith_for(r):
    a, b, c = pick(r, ["0", "1", "5", "-2"]), pick(r, ["3", "5", "7", "0"]), pick(r, ["1", "2", "3"])
    return f"for (( i={a}; i<{b}; i+={c} )); do printf '%s ' \"$i\"; done; echo; {SHOW}"


def u_arith_base(r):
    return pick(r, [
        'echo $((10#$n)) $((0x$a0)) $((2#101 + 8#17))',
        'echo $((10#08 + 10#09))',
        'echo $((16#ff)) $((16#FF)) $((36#Zz)) $((62#zZ)) $((64#_@))',
        'echo $((0x7fffffffffffffff + 1)) $((-9223372036854775807 - 2)) $((9223372036854775807 * 2))',
        'echo $((-7 / 2)) $((-7 % 3)) $((7 % -3)) $((-7 >> 1)) $((1 << 63)) $((1 << 64))',
        'echo $((2 ** 62)) $((2 ** 63)) $((2 ** 64)) $((-2 ** 63)) $((0 ** 0)) $((3 ** 0))',
        'echo $((~0)) $((~5)) $((!0)) $((!5)) $((- -3)) $((+ +3)) $((-(-3)))',
        'echo $((1 ? 2 : 3 ? 4 : 5)) $((0 ? 2 : 0 ? 4 : 5))',
        'echo $((1,2,3)) $((x=3, y=4, x*y))',
        'echo $(( a )) $(( s )) $(( n + a ))',
        'echo $((1 + 2 * 3 - 4 / 2 % 3)) $((2 * 3 ** 2)) $((-3 ** 2))',
        'echo $((1 < 2 == 1)) $((3 > 2 > 1)) $((1 | 2 ^ 3 & 4)) $((1 || 0 && 0))',
        'echo $(( 5 > 3 ? 10 : 20 )) $(( 0 || 5 )) $(( 3 && 0 ))',
        'x=5; echo $((x++ + ++x)) $x $((x-- - --x)) $x',
        'x=2; echo $((x += x *= 3)) $x $((x <<= 2)) $((x |= 1)) $((x ^= 3)) $((x %= 5))',
        'echo $((0 && (x = 9))) $x $((1 || (x = 9))) $x $((1 && (x = 9))) $x',
        'echo $(( 0x )) $((1 +))',
        'echo $((1/0)); echo rc=$?',
        'echo $((7 % 0)); echo rc=$?',
        'echo $((2 ** -1)); echo rc=$?',
        'n=010; echo $((n)) $((n + 1)); n=0x10; echo $((n)); n=" 7 "; echo $((n))',
        'n=1+2; echo $((n)) $((n * 2)); n=x; x=4; echo $((n * 2))',
        'declare -i k=2+3; echo $k; k+=4; echo $k; k=k*2; echo $k',
        'echo $(( "3" + 1 ))',
        'echo $(($n + $x)) $(($e + 1)) $((${n}0 + 1))',
        'echo "$((n))" "$(( n ))" "$[n+1]"',
    ])


def u_arith_index(r):
    e = arith(r, 1, allow_assign=False)
    return pick(r, [
        f'echo "${{arr[{e}]-unset}}"',
        f'echo "${{b:{e}:{pick(r, ["2", "3", "n"])}}}"',
        f'echo "${{s: {e}}}"',
        f'echo "${{arr[@]:{pick(r, ["0", "1", "2", "-2", "x"])}:{pick(r, ["1", "2", "9", "y"])}}}"',
        f'echo "${{n:-$(({e}))}}"',
        f'z[{e}]=q 2>/dev/null; echo "${{#z[@]}}"',
    ])


def pe_inner(r, v):
    k = r.randrange(44)
    if k == 0:
        return v
    if k == 1:
        return f"#{v}"
    if k in (2, 3):
        return f"{v}:-{word(r)}"
    if k == 4:
        return f"{v}-{word(r)}"
    if k in (5, 6):
        return f"{v}:+{word(r)}"
    if k == 7:
        return f"{v}+{word(r)}"
    if k in (8, 9):
        return f"{v}#{pat(r)}"
    if k in (10, 11):
        return f"{v}##{pat(r)}"
    if k in (12, 13):
        return f"{v}%{pat(r)}"
    if k in (14, 15):
        return f"{v}%%{pat(r)}"
    if k in (16, 17):
        return f"{v}/{pat(r, True)}/{word(r).replace('/', '')}"
    if k in (18, 19):
        return f"{v}//{pat(r, True)}/{word(r).replace('/', '')}"
    if k == 20:
        return f"{v}/#{pat(r, True)}/{word(r).replace('/', '')}"
    if k == 21:
        return f"{v}/%{pat(r, True)}/{word(r).replace('/', '')}"
    if k == 22:
        return f"{v}/{pat(r, True)}"
    if k == 23:
        return f"{v}//{pat(r, True)}"
    if k in (24, 25):
        return f"{v}:{pick(r, ['0', '1', '2', '5', ' -2', ' -3', '100', 'n', '1+1', ' -n', ''])}"
    if k in (26, 27):
        return f"{v}:{pick(r, ['0', '1', '2', ' -2'])}:{pick(r, ['0', '1', '3', '100', '-1', '-2', 'x', ' -1'])}"
    if k == 28:
        return f"{v}^"
    if k == 29:
        return f"{v}^^"
    if k == 30:
        return f"{v},"
    if k == 31:
        return f"{v},,"
    if k == 32:
        return f"{v}{pick(r, ['^', '^^', ',', ',,'])}{pat(r)}"
    if k == 33:
        return f"{v}@{pick(r, ['U', 'L', 'u', 'Q'])}"
    if k == 34:
        return f"{v}:={word(r)}"
    if k == 35:
        return f"{v}={word(r)}"
    if k == 36:
        return f"{v}:?{word(r)}"
    if k == 37:
        return f"{v}:-${{{pick(r, VARS)}:-{word(r)}}}"
    if k == 38:
        return f"{v}#{pick(r, ['*', '?', '[a-z]'])}"
    if k == 39:
        return f"{v}/{pick(r, ['a', 'l', ' ', 'o'])}/{pick(r, ['', '/'])}".replace("//", "/\\/")
    if k == 40:
        return f"{v}%{pick(r, ['*', '.*', '/*', '*.*', '.[a-z]*'])}"
    if k == 41:
        return f"{v}##{pick(r, ['*/', '*.', '*:', '* '])}"
    return f"{v}%%{pick(r, ['/*', '.*', ':*', ' *'])}"


def pe_ctx(r, inner):
    k = r.randrange(12)
    pe = "${" + inner + "}"
    show = 'echo "[$a][$b][$e][$u]"' if re.search(r"^\w+:?=", inner) else ""
    if k < 3:
        s = f"printf '<%s>' \"{pe}\"; echo"
    elif k < 5:
        s = f"printf '<%s>' {pe}; echo"
    elif k == 5:
        s = f'r2={pe}; echo "[$r2]"'
    elif k == 6:
        s = f"echo {pe}"
    elif k == 7:
        s = f'printf "<%s>" "pre{pe}post" pre{pe}post; echo'
    elif k == 8:
        s = f"[[ {pe} == {pat(r).replace(" ", "\\ ")} ]] && echo m || echo n"
    elif k == 9:
        s = f'case {pe} in {pat(r).replace(" ", "\\ ")}) echo p1;; *) echo p2;; esac'
    elif k == 10:
        s = f'for t in {pe}; do echo "<$t>"; done'
    else:
        s = f'printf "<%s>" {pe}{pe} "{pe}" "{pe} {pe}"; echo'
    return s + ("; " + show if show else "")


def u_pexp(r):
    return pe_ctx(r, pe_inner(r, pick(r, VARS)))


def u_pexp_special(r):
    return pick(r, [
        'ref=a; echo "${!ref}" "${!ref:-d}" "${!ref%l*}" "${#ref}"',
        'ref=nope; echo "[${!ref}]" "[${!ref-d}]"',
        'echo "${!a*}" "${!n@}"',
        'echo "${#a}" "${#e}" "${#u}" "${#b}" "${#w}"',
        'echo "${a:-}" "${u:-}" "${u-}" "${e-X}" "${e:-X}" "${e+X}" "${e:+X}"',
        'echo "${s,,}" "${s^^}" "${s,}" "${s^}" "${s^^[lo]}" "${s,,[A-Z]}"',
        'echo "${p##*/}" "${p%/*}" "${p%%.*}" "${p#*.}" "${p%.gz}" "${p/.tar./.}"',
        'echo "${p//\\//:}" "${p//[aeiou]/_}" "${p//[!a-z]/}"',
        'echo "${s// /_}" "${s/ /}" "${s/#H/J}" "${s/%d/D}" "${s/#x/J}" "${s/o/}"',
        'echo "${s:0:5}" "${s:6}" "${s: -5}" "${s: -5:2}" "${s:2:-2}" "${s::3}"',
        'echo "${a//l/L}" "${a/l*/Z}" "${a/#h/H}" "${a//?/.}" "${a//*/x}" "${a/*/x}"',
        'f=${a:+"$b"}; printf "<%s>" $f; echo',
        'v=${u:=$b}; echo "$v|$u"; printf "<%s>" ${u:=again}; echo',
        'unset u; echo "${u:=\\"q\\"}" "${u}"',
        'echo "${a:-"$b"}" "${u:-"x y"}" ${u:-"x y"} ${u:-x y}',
        'echo "${u:-$(echo sub)}" "${u:-$((1+1))}" "${u:-`echo bt`}"',
        'echo ${u:-a b  c} "${u:-a b  c}" ${u:-"a b  c"} "${u:-\'a b\'}"',
        'echo "${a:+${b:+inner}}" "${u:+${b:+inner}}"',
        'printf "<%s>" "${w}" ${w} "${w# }" "${w## }" "${w%% }"; echo',
        'echo "${q//\\*/STAR}" "${q//[*?]/_}" "${q//\\[/<}" "${q#a\\*}" "${q%\\]}" "${q#"a*"}" "${q#a*}"',
        'pt="a*"; echo "${q#$pt}" "${q#"$pt"}" "${q%%$pt}"',
        'echo "${a%l}" "${a%%l*}" "${a%?}" "${a%??}" "${a#?}" "${a#*l}" "${a##*l}" "${a%[a-z]}"',
        'echo "${#}" "${#@}" "${#*}" "$#"',
        'echo "${a@Q}" "${b@Q}" "${e@Q}" "${w@Q}"',
        'echo "${@:-none}" "${*:-none}" "${1:-none}"',
        'echo ${a:1:2}${b:0:1}${s: -1}',
        'echo "${a:2}" "${a:5}" "${a:6}" "${a:-1}" "${a: -1}" "${a:0:-1}" "${a:0:0}"',
        'echo "${s:1:1}${s:3:1}" "${s:$((n-40)):2}" "${s:${#a}}"',
    ])


def arr_inner(r):
    v = pick(r, ARR)
    k = r.randrange(28)
    sel = pick(r, ["@", "*"])
    if k == 0:
        return f"{v}[{sel}]"
    if k == 1:
        return f"#{v}[{sel}]"
    if k == 2:
        return f"!{v}[{sel}]"
    if k == 3:
        return f"{v}[{pick(r, ['0', '1', '2', '3', '9', '-1', '-2', 'x', 'y', 'i+1'])}]"
    if k == 4:
        return f"#{v}[{pick(r, ['0', '1', '3'])}]"
    if k == 5:
        return f"{v}[{sel}]:{pick(r, ['0', '1', '2', '-2', '9'])}"
    if k == 6:
        return f"{v}[{sel}]:{pick(r, ['0', '1', '2'])}:{pick(r, ['0', '1', '2', '9'])}"
    if k == 7:
        return f"{v}[{sel}]#{pat(r)}"
    if k == 8:
        return f"{v}[{sel}]%{pat(r)}"
    if k == 9:
        return f"{v}[{sel}]/{pat(r, True)}/{word(r).replace('/', '')}"
    if k == 10:
        return f"{v}[{sel}]//{pat(r, True)}/{word(r).replace('/', '')}"
    if k == 11:
        return f"{v}[{sel}]^^"
    if k == 12:
        return f"{v}[{sel}],"
    if k == 13:
        return f"{v}[{sel}]:-{word(r)}"
    if k == 14:
        return f"{v}[{sel}]:+{word(r)}"
    if k == 15:
        return f"{v}[{pick(r, ['1', '3', '9'])}]:-{word(r)}"
    if k == 16:
        return f"{v}[{pick(r, ['1', '3', '9'])}]:+{word(r)}"
    if k == 17:
        return f"{v}[{pick(r, ['1', '3'])}]#{pat(r)}"
    if k == 18:
        return f"{v}[{pick(r, ['1', '3'])}]/{pat(r, True)}/Z"
    if k == 19:
        return f"{v}[{pick(r, ['1', '3'])}]:{pick(r, ['1', '2'])}:{pick(r, ['1', '2'])}"
    if k == 20:
        return f"{v}[{pick(r, ['1', '3'])}]^^"
    if k == 21:
        return f"{v}[{sel}]@U"
    if k == 22:
        return f"{v}[{sel}]@Q"
    return f"{v}[{sel}]"


def u_arrexp(r):
    inner = arr_inner(r)
    pe = "${" + inner + "}"
    return pick(r, [
        f"printf '<%s>' \"{pe}\"; echo",
        f"printf '<%s>' {pe}; echo",
        f"printf '<%s>' \"x{pe}y\"; echo",
        f"printf '<%s>' x{pe}y; echo",
        f'for t in "{pe}"; do echo "<$t>"; done',
        f'for t in {pe}; do echo "<$t>"; done',
        f'r2=({pe}); echo "${{#r2[@]}}"',
        f'r2="{pe}"; echo "[$r2]"',
    ])


def u_arrmut(r):
    return pick(r, [
        'arr+=(six "se ven"); printf "<%s>" "${arr[@]}"; echo "${#arr[@]}"',
        'arr[7]=x; printf "<%s>" "${!arr[@]}"; echo; echo "${#arr[@]}"',
        'unset "arr[1]"; printf "<%s>" "${arr[@]}"; echo; printf "<%s>" "${!arr[@]}"; echo',
        'arr[1]=; printf "<%s>" "${arr[@]}"; echo',
        'arr=("${arr[@]}" new); echo "${#arr[@]}" "${arr[5]}"',
        'arr=(); echo "${#arr[@]}" "${arr[@]-none}" "[${arr[*]}]"',
        'unset arr; echo "${#arr[@]}" "[${arr[0]-unset}]"',
        'new=(a b c); new[1]+=X; echo "${new[@]}"; new+=(d); echo "${new[@]}"',
        'new=({a,b}{1,2}); echo "${new[@]}" "${#new[@]}"',
        'new=($b); echo "${#new[@]}"; new=("$b"); echo "${#new[@]}"',
        'new=(*.txt); echo "${#new[@]}" "${new[@]}"',
        'new=([2]=c [0]=a b); echo "${!new[@]}" "${new[@]}"',
        'new=(1 2 3 4 5); echo "${new[@]:1:3}" "${new[@]: -2}" "${new[@]:3}"; set -- "${new[@]}"; echo $# "${@:2:2}"',
        'new=(a b c); for ix in "${!new[@]}"; do echo "$ix=${new[ix]}"; done',
        'declare -a da=(x y); da[5]=z; echo "${#da[@]}" "${da[@]}"',
        'new=(a b); new[${#new[@]}]=c; echo "${new[@]}"; echo "${new[-1]}" "${new[${#new[@]}-1]}"',
        'x="a b c"; new=($x); echo "${#new[@]}"; IFS=,; new=($x); echo "${#new[@]}"; IFS=$\' \\t\\n\'',
        'read -ra new <<< "p q  r"; echo "${#new[@]}" "${new[1]}"',
        'mapfile -t lines <<< $\'a\\nb\\nc\'; echo "${#lines[@]}" "${lines[2]}"',
    ])


def u_quoting(r):
    atoms = [
        "'single $a'", '"dq $a"', "\\$a", "\\ ", '\\"', "$'x\\ty'", '""', "''", "$a", '"$b"', "$b", "${b}", "'$a'", "\"'\"",
        "'\"'", '"\\$"', '"\\\\"', '"\\`"', "a\\b", '"a\\b"', '"a\\\\b"', "$'\\x41\\101\\u0042'", "\\n", "$'a\\nb'", "x$e", '"$e"x',
        '$e""', "$e", '"x"y', "\\'", "\\\\", "$'\\''", '"$(echo "i n")"', "'a'\"b\"c", '"${a}"', "$a$b", "\"$a\"'$b'$s", "$q", '"$q"',
        "\\*", "'*'", "*", "?", "[ab]", "~", '"~"', "~root", "a\\ b", "\\\\\\\\", "'\\\\'", '"\\\\\\\\"', "'$'", '"$"', '"$ a"',
 "${a}b", "$a-b", "$a.b", '$a"b"', "$((1+1))x", "$'\\x00x'", "{a,b}", '"{a,b}"', "\\{a,b\\}",
    ]
    words = ["".join(pick(r, atoms) for _ in range(r.randint(1, 3))) for _ in range(r.randint(1, 3))]
    return "printf '<%s>' " + " ".join(words) + "; echo"


def u_quoting_cmd(r):
    return pick(r, [
        'echo "a\\\nb" a\\\nb',
        "echo 'it'\\''s' \"say \\\"hi\\\"\" 'multi\nline'",
        'echo "$(echo "a b")"$(echo c d)',
        'echo $a$b"$a$b"\'$a$b\'',
        'echo "tab:\t|" \'tab:\t|\' $\'tab:\\t|\'',
        'x=a\\ b; echo "$x"; echo $x',
        'x="a  b"; y=$x; echo $y "$y"; z=$x$x; echo "$z"',
        'x=~; [ "$x" = "$HOME" ] && echo home; echo ~ | grep -q "^$HOME$"; echo $?',
        'a=1 b=2 c=$a; echo "$a $b $c"',
        'a=1 echo "$a"; echo "$a"',
        'a=1; a=2 b=$a eval echo \\$a \\$b; echo $a',
        'x="*"; echo $x; echo "$x"; echo \'$x\'',
        'x=" * "; set -f; echo $x; set +f',
        'echo \\\\ \\a \\\' \\"',
        'echo "\\a\\b\\c" \'\\a\\b\\c\' "\\$" "\\\\" "\\"" "\\\'"',
        'echo "a"\'b\'c"d"',
        'echo ""; echo "" ""; echo -n ""; echo "x" ""',
        "echo '' '' x",
        'a=; echo "[$a]" "[${a-d}]" "[${a:-d}]"',
        'echo a#b #c\necho "a#b" \'#\' \\#',
        'echo `echo "a b"` "`echo "c d"`" `echo \\`echo nested\\``',
        'echo $(echo \'"\') "$(echo \'"\')" $(echo "\'")',
        'echo "$(echo "$(echo "$(echo deep)")")"',
        'echo $\'a\\tb\' $\'\\e[0m\' | od -c | head -2',
        'echo -e \'a\\tb\\nc\' ; echo -e "x\\cy"; echo -n a; echo -n b; echo',
        'echo -ne "no newline\\n"; echo -E "a\\nb"; echo -en "a\\n"; echo -- -n; echo -nn x; echo -x',
    ])


def u_ifs(r):
    seps = ["':'", "' :'", "','", "''", "' '", "$'\\n'", "'ab'", "': '", "$' \\t\\n'", "'/'", "'o'", "' l'"]
    vals = ["l", "w", "b", "s", "p", "q", "a", "e", "t", "n"]
    sep = pick(r, seps)
    v = pick(r, vals)
    return pick(r, [
        f'IFS={sep}; set -- ${v}; echo "$#"; printf "<%s>" "$@"; echo; unset IFS',
        f'IFS={sep}; set -- "${v}"; echo "$#"; unset IFS',
        f'IFS={sep}; echo "$*" "${{*}}"; set -- {pick(r, ["a b c", "x y", "one"])}; echo "$*"; echo $*; printf "<%s>" "$@"; echo; unset IFS',
        f'IFS={sep}; for t in ${v}; do printf "<%s>" "$t"; done; echo; unset IFS',
        f'IFS={sep} read -r r1 r2 r3 <<< "${v}"; echo "[$r1][$r2][$r3]"',
        f'IFS={sep} read -r r1 <<< "${v}"; echo "[$r1]"',
        f'IFS={sep} read -ra rr <<< "${v}"; echo "${{#rr[@]}}"; printf "<%s>" "${{rr[@]}}"; echo',
        f'IFS={sep}; r2=${v}; echo "[$r2]"; r3=(${v}); echo "${{#r3[@]}}"; unset IFS',
        f'IFS={sep}; set -- a "b c" d; echo "$*"; echo "$@"; echo "${{*:2}}" "${{arr[*]}}"; unset IFS',
        f'IFS={sep}; x=${{{v}:-d e}}; echo "$x"; printf "<%s>" ${{u:-d:e f}}; echo; unset IFS',
        f'IFS={sep}; printf "<%s>" $(echo "${v}"); echo; unset IFS',
        f'IFS={sep}; printf "<%s>" {pick(r, ["$a:$b", "a:b", "$a$e$b", "${e}x"])}; echo; unset IFS',
        'unset IFS; set -- $w; echo $#; IFS=; set -- $w; echo $#; set -- "$w"; echo $#',
        'IFS=:; printf "<%s>" $l; echo; IFS=": "; printf "<%s>" $l; echo; unset IFS',
        'oldifs=$IFS; IFS=,; echo "$*"; IFS=$oldifs; echo "$*"',
        'printf "<%s>" $b $w "$w" ${e}${w}; echo',
        f'while IFS={sep} read -r f1 f2; do echo "[$f1][$f2]"; done <<EOF\na:b c\n:x\n  d : e \n\nEOF',
        'set -- a b c; IFS=-; echo "$*" "${*}" "${@}"; x="$*"; echo $x; unset IFS',
        'set --; IFS=:; echo "[$*]" "[$@]" $#',
    ])


def u_positional(r):
    setters = ["set -- one 'two words' '' four", "set -- a b c d e", "set -- ' lead' 'trail ' ''", "set --", "set -- x", "set -- '' ''"]
    show = pick(r, [
        'echo "$#"; printf "<%s>" "$@"; echo',
        'printf "<%s>" $@; echo',
        'printf "<%s>" "$*"; echo',
        'printf "<%s>" $*; echo',
        'printf "<%s>" "x$@y"; echo',
        'printf "<%s>" "$@$@"; echo',
        'printf "<%s>" "${@:2}"; echo',
        'printf "<%s>" "${@:2:1}"; echo',
        'printf "<%s>" "${@: -1}" "${@: -2}"; echo',
        'printf "<%s>" "${@/o/0}" ; echo',
        'printf "<%s>" "${@#?}" ; echo',
        'printf "<%s>" "${*:-def}" "${1:-def}" "${9:-def}"; echo',
        'shift; echo "$# $1"',
        'shift 2; echo "$# $1"',
        'shift 9; echo "rc=$? $#"',
        'for t; do printf "<%s>" "$t"; done; echo',
        'for t in "$@"; do printf "<%s>" "$t"; done; echo',
        'for t in $@; do printf "<%s>" "$t"; done; echo',
        'for t in "$*"; do printf "<%s>" "$t"; done; echo',
        'echo "${!#}" "${#}" "${#1}" "$0" | sed "s,$PWD,CWD,; s,/[^ ]*case.sh,SCRIPT,"',
        'cnt() { echo "$#"; }; cnt "$@"; cnt $@; cnt "$*"; cnt $*; cnt "$@" x "$@"; cnt "" "$@"',
        'arg() { printf "<%s>" "$@"; echo; }; arg "$@"; arg a"$@"b; arg "$@"; arg "${@:1}"; arg "${@:0}" | sed "s,/[^<>]*case.sh,SCRIPT,"',
        'while [ $# -gt 0 ]; do printf "[%s]" "$1"; shift; done; echo',
        'while (( $# )); do echo -n "$1,"; shift; done; echo',
        'set -- "$@" extra; echo $# "${@: -1}"; set -- "${@:2}"; echo $#',
        'f() { echo "$#:$*"; shift; echo "$#:$*"; }; f "$@"; echo "$#:$*"',
        'f() { set -- x y; echo "$#"; }; f a; echo "$#"',
        'while getopts "ab:c" opt; do echo "opt=$opt arg=${OPTARG-} ind=$OPTIND"; done; echo "rest: ${*:$OPTIND}"',
    ])
    if "getopts" in show:
        setters = ["set -- -a -b val -c rest more", "set -- -ab val x", "set -- -bval -c", "set -- x -a", "set --", "set -- -- -a", "set -- -z -a"]
    return pick(r, setters) + "\n" + show


def brace_item(r, d=0):
    k = r.random()
    if k < 0.35 or d >= 2:
        return pick(r, ["a", "b", "c", "x1", "", "$a", "'q q'", '"d d"', "1", "ab", "-"])
    if k < 0.55:
        return "{" + ",".join(brace_item(r, d + 1) for _ in range(r.randint(2, 3))) + "}"
    return brace_item(r, d + 1)


def brace_word(r):
    k = r.random()
    if k < 0.45:
        body = "{" + ",".join(brace_item(r) for _ in range(r.randint(1, 4))) + "}"
    elif k < 0.8:
        a = pick(r, ["1", "5", "01", "08", "-3", "a", "z", "A", "0", "10", "09"])
        b = pick(r, ["3", "10", "-3", "e", "a", "Z", "12", "1", "0", "100", "5"])
        step = pick(r, ["", "", "..2", "..3", "..-1", "..-2", "..5"])
        body = "{" + a + ".." + b + step + "}"
    else:
        body = pick(r, ["{}", "{a}", "{,}", "{a,}", "{,a}", "{a,b", "a,b}", "{a..}", "{..a}", "{1..a}", "\\{a,b\\}", '"{a,b}"', "{a,b}\\{", "{{a,b}}", "{a,{b,c}}", "{a\\,b,c}", "{'a,b',c}", "{a,b}{", "${a}{1,2}", "{$a,$b}", "{1..$n}", "{$x..$y}", "${x}{,}", "{a,b}$e"])
    return pick(r, ["", "", "pre", "p-"]) + body + pick(r, ["", "", "post", "-s", ".txt"]) + (brace_word(r) if chance(r, 0.15) else "")


def u_brace(r):
    words = " ".join(brace_word(r) for _ in range(r.randint(1, 2)))
    return pick(r, [
        f"echo {words}",
        f"printf '<%s>' {words}; echo",
        f"for t in {words}; do printf '<%s>' \"$t\"; done; echo",
        f"set -- {words}; echo $# \"$@\"",
        f"x={words}; echo \"$x\"",
        f"r2=({words}); echo \"${{#r2[@]}}\" \"${{r2[@]}}\"",
        "cp a.txt {b,d}.txt 2>/dev/null; echo rc=$?; ls *.txt | tr '\\n' ' '; echo",
        "echo {a,b}{1,2}{x,y} {a..c}{1..2} {1..3}{a,b}",
        "echo file{1..3}.txt; echo {A..C}; echo {a..c}{a..c} | wc -w",
        "mkdir -p d{1,2}/s{a,b}; find d1 d2 -type d | sort | tr '\\n' ' '; echo",
    ])


def heredoc_body(r):
    lines = []
    for _ in range(r.randint(1, 4)):
        lines.append(pick(r, [
            "plain text", "$a and ${b}", "$(echo sub) and $((1+2))", "\\$a escaped \\\\ \\` \\x", "tab\there", "  indented  ", "",
            "'single' \"double\"", "${u:-default} ${a:0:2} ${#a}", "`echo bt`", "line with trailing backslash \\", "$arr ${arr[1]}", "$ alone $",
            "EOFX", "EO", "  EOF", "$((n*2)) $((x+y))", "\\\\n literal", "${a/l/L}", "a\\\nb", "\\", "$@ $* $#", "<$e>", "{a,b} ~ *",
        ]))
    return "\n".join(lines)


def u_heredoc(r):
    body = heredoc_body(r)
    delim = pick(r, ["EOF", "EOF", "'EOF'", '"EOF"', "\\EOF", "END", "E_O_F"])
    bare = delim.strip("'\"\\")
    dash = chance(r, 0.2)
    if dash:
        body = "\n".join("\t" + ln for ln in body.split("\n"))
        close = "\t" + bare if chance(r, 0.5) else bare
    else:
        close = bare
    op = "<<-" if dash else "<<"
    consumer = pick(r, [
        "cat", "cat", "cat", "while IFS= read -r ln; do printf '[%s]\\n' \"$ln\"; done", "while read ln; do printf '[%s]\\n' \"$ln\"; done",
        "tr a-z A-Z", "wc -l", "sort", "{ read -r first; echo \"first=$first\"; }", "cat > hd.out; wc -c < hd.out", "sed s/a/A/", "head -n 1",
    ])
    tail = pick(r, ["", "", "; echo rc=$?", " | cat -A", " && echo ok", " > hd.txt; cat hd.txt"])
    return f"{consumer} {op}{delim}{tail}\n{body}\n{close}"


def u_heredoc_misc(r):
    return pick(r, [
        'cat <<A; cat <<B\nfirst\nA\nsecond\nB',
        'cat <<A <<B\nfirst\nA\nsecond\nB',
        'f() { cat <<EOF\nin func $1\nEOF\n}\nf one; f two',
        'x=$(cat <<EOF\nin sub $a\nEOF\n); echo "[$x]"',
        'cat <<EOF | tr a-z A-Z\nhello $a\nEOF',
        'for k in 1 2; do cat <<EOF\nloop $k\nEOF\ndone',
        'cat <<< "here string $a"; cat <<< $b; cat <<< "$b $e"',
        'read -r v <<< "  spaced  "; echo "[$v]"; read v <<< "  spaced  "; echo "[$v]"; IFS= read -r v <<< "  spaced  "; echo "[$v]"',
        'cat <<EOF\n$(cat <<IN\ninner $a\nIN\n)\nouter\nEOF',
        'cat << EOF\nspace before delim\nEOF',
        'cat <<EOF >hd1; cat hd1\nto file\nEOF',
        'cat <<"EOF"\nquoted "delim" $a $(x)\nEOF',
        'if true; then\n  cat <<EOF\n  in if\nEOF\nfi',
        'cat <<-EOF\n\t\tstripped\n\t  keep\n\tEOF',
        'cat <<EOF\nno newline at end $a\nEOF',
        'w1=1; cat <<EOF\n$((w1 + 1)) ${w1}x $w1y ${w1:-d}\nEOF',
        'cat <<EOF\n\\$HOME \\\\$a \\` $`\nEOF',
        'while read -r l1; do echo "got $l1"; done <<EOF\none\ntwo\n\nthree\nEOF',
        'cat <<EOF\na\\\nb\nEOF',
        'cat <<\'EOF\'\na\\\nb $a \\n\nEOF',
        'cat <<EOF\ntrailing space \nEOF',
        'cat <<EOF\n\nEOF\necho after',
        'cat <<EOF\nEOF\necho empty',
        'cat <<EOF; echo same line\nbody\nEOF',
    ])


def u_case(r):
    word_ = pick(r, ['"$a"', "$a", '"$s"', "$n", '"$p"', "''", "$e", '"x y"', "abc", "$u", '"$q"', "a.txt", ".hidden", "A", "-", "$?"])
    patterns = []
    for _ in range(r.randint(2, 4)):
        alts = [pick(r, [
            "*", "?", "h*", "*o", "*l*", "hello", "[a-h]*", "[!a-h]*", "[[:upper:]]*", "[[:digit:]]*", "??", "?*", '"x y"', "x\\ y", "$a", '"$a"',
            "$n", "4?", "*.txt", "*/*", ".*", "\\*", "'*'", "a|b", "abc", "[A-Z]", "[a-z]", "''", '""', "$e", "[]]", "[^a]*", "*[0-9]", "$q", '"$q"', "h$e", "-",
        ]) for _ in range(r.randint(1, 2))]
        term = pick(r, [";;", ";;", ";;", ";&", ";;&"])
        patterns.append(f"  {'|'.join(alts)}) echo \"m{len(patterns)}\"{pick(r, ['', '; true', '; false'])} {term}")
    tail = pick(r, ["", "echo \"rc=$?\""])
    return f"case {word_} in\n" + "\n".join(patterns) + "\nesac\n" + tail


def cmdsub(r, d=0):
    k = r.random()
    inner = pick(r, [
        "echo a", "echo $a", "printf 'a\\n\\n\\n'", "echo a b  c", "echo \"$b\"", "printf '%s' x", "echo ')'", "echo \"(\"", "echo '`'", "echo 'a b' | tr a-z A-Z",
        "case x in x) echo y;; esac", "( echo sub )", "{ echo grp; }", "echo $((1+2))", "true", "false", "exit 3", "echo $a; echo $b", "echo \"a\\\"b\"",
        "echo \\)", "echo 'single )'", "printf '%s\\n' one two", "echo \"$((1+2))\"", "if true; then echo t; fi", "for t in 1 2; do echo $t; done", "echo # comment ) here\n",
        "echo `echo btick`", "echo \"`echo btick`\"", "x=5; echo $x", "echo $(( (1+2)*3 ))", "echo $x; (exit 4)", "echo '$a'", "echo \"\\$a\"", "echo a\\\nb",
        "while false; do :; done", "echo $(echo $(echo nested))", "cat <<EOF\nin $a\nEOF\n", "echo hi >&2", "echo ${a:-d}", "echo \"${a:-d}\"", "echo ${a#h}",
    ])
    if d < 2 and chance(r, 0.3):
        inner = f"echo {cmdsub(r, d + 1)}"
    if k < 0.15 and not re.search(r"[$`\\\n]", inner):
        return "`" + inner + "`"
    return "$(" + inner + ")"


def u_cmdsub(r):
    c = cmdsub(r)
    c2 = cmdsub(r)
    return pick(r, [
        f'printf "<%s>" {c}; echo',
        f'printf "<%s>" "{c}"; echo',
        f'v={c}; echo "[$v] rc=$?"',
        f'echo "pre-{c}-post" {c2}',
        f'v={c} w={c2}; echo "[$v][$w]"',
        f'echo {c}; echo rc=$?',
        f'v="x{c}"; echo "[$v]"',
        f'if {c} ; then echo t; else echo f; fi',
        f'if [ -n "{c}" ]; then echo nonempty; else echo empty; fi',
        f'for t in {c}; do printf "<%s>" "$t"; done; echo',
        f'echo $(( {pick(r, ["1", "2"])} + {pick(r, ["$(echo 3)", "$(( 4 ))", "`echo 5`"])} ))',
        f'echo "$(echo "$(echo "{c}")")"',
        f'echo {c}{c2}',
        f'x={c}; y=${{x:-d}}; echo "$y"',
        'f=file1; echo hi > $f; echo "$(< $f)" $(<$f) "$(cat < $f)"',
        'echo "$(printf "a\\n\\n")" "[$(printf "\\n\\na")]" "[$(printf "a \\n")]"',
        'x=$(echo a; echo b); echo "$x"; echo $x; y=($x); echo ${#y[@]}',
        'echo $(echo -n); echo "[$(echo -n)]"; echo [$(true)]',
        'r=$(exit 5); echo $?; r=$(true; exit 6); echo $?; echo $(exit 7) $?',
        'echo "$(echo a; false)" $?; v=$(false) && echo ok || echo bad',
        'ret() { return 4; }; v=$(ret); echo $?; v=$(ret) || echo failed',
        'echo $(case a in a) echo 1;; b) echo 2;; esac) $(case b in a) echo 1;; b) echo 2;; esac)',
        'echo $( ( echo a; echo b ) | sort -r )',
        'echo "$(echo "inner \\"quoted\\"")"',
        'v=$(printf "%s\\n" "line 1" "line 2" | while read -r l1; do echo "<$l1>"; done); echo "$v"',
        'v=$(echo "a b" | { read p1 p2; echo "$p2 $p1"; }); echo "$v"',
        'x=1; y=$(x=2; echo $x); echo "$x $y"',
        'f() { echo "in f"; return 2; }; out=$(f); rc=$?; echo "$out $rc"',
        'echo $(( $(echo 6) * $(echo 7) )) "$(($(echo 1)+$(echo 2)))"',
        'echo "`echo \\`echo deep\\``"',
        'echo `echo \\$a` "`echo \\$a`" "`echo "\\$a"`"',
        'echo $(echo a | cat | cat) "$(echo "x" "y")"',
        'echo $(for t in 1 2 3; do printf "%s," "$t"; done)',
        'echo "$(cd /tmp && pwd)" | sed s,^/tmp,TMP,; pwd | wc -l',
    ])


def loop_body(r, var, depth, inside_nested):
    stmts = []
    for _ in range(r.randint(1, 3)):
        k = r.randrange(11)
        if k == 0:
            stmts.append(f"if [ ${var} -eq {pick(r, ['1', '2', '3'])} ]; then continue{' ' + pick(r, ['', '2']) if inside_nested else ''}; fi")
        elif k == 1:
            stmts.append(f"if [ ${var} -eq {pick(r, ['2', '3', '4'])} ]; then break{' ' + pick(r, ['', '2']) if inside_nested else ''}; fi")
        elif k == 2:
            stmts.append(f'echo "{var}=${var}"')
        elif k == 3:
            stmts.append(f'case ${var} in 2) continue;; 3) echo three;; esac')
        elif k == 4:
            stmts.append(f'(( ${var} % 2 )) && continue')
        elif k == 5:
            stmts.append(f'[ ${var} -ge 3 ] && break')
        elif k == 6:
            stmts.append(f'echo "sum=$(( ${var} + {pick(r, ["1", "10"])} ))"')
        elif k == 7:
            stmts.append(f'[ ${var} -lt 2 ] || echo "big ${var}"')
        elif k == 8:
            stmts.append('true; echo "rc=$?"')
        elif k == 9:
            stmts.append('cnt=$((cnt + 1))')
        else:
            stmts.append(f'echo "${var}" | tr 0-9 a-j')
    return "\n".join("  " * (depth + 1) + s for s in stmts)


def loop(r, depth=0, var="i2"):
    kind = r.randrange(6)
    ind = "  " * depth
    inner_nested = depth > 0
    body = loop_body(r, var, depth, inner_nested)
    if depth == 0 and chance(r, 0.5):
        nvar = "j2"
        body = body + "\n" + loop(r, depth + 1, nvar)
    if kind == 0:
        head = f"for {var} in {pick(r, ['1 2 3 4 5', '1 2 3', '{1..4}', '$(seq 1 4)', '3 2 1', '1', '', '1 2 3 4 5 6'])}; do"
    elif kind == 1:
        head = f"for (( {var}=1; {var}<={pick(r, ['3', '5', '2'])}; {var}++ )); do"
    elif kind == 2:
        return f"{ind}{var}=0\n{ind}while [ ${var} -lt {pick(r, ['3', '5'])} ]; do\n{ind}  {var}=$(( {var} + 1 ))\n{body}\n{ind}done"
    elif kind == 3:
        return f"{ind}{var}=0\n{ind}until [ ${var} -ge {pick(r, ['3', '5'])} ]; do\n{ind}  {var}=$(( {var} + 1 ))\n{body}\n{ind}done"
    elif kind == 4:
        return f"{ind}{var}=0\n{ind}while (( {var}++ < {pick(r, ['3', '5'])} )); do\n{body}\n{ind}done"
    else:
        head = f"for {var} in 1 2 3 4; do"
    return f"{ind}{head}\n{body}\n{ind}done"


def u_loop(r):
    tail = pick(r, ['echo "after: i2=${i2-} j2=${j2-} cnt=${cnt-} rc=$?"', 'echo "rc=$?"', 'echo done'])
    s = loop(r)
    if chance(r, 0.15):
        s += pick(r, [" | cat", " > loop.out; cat loop.out", " | wc -l"])
    return s + "\n" + tail


def u_loop_misc(r):
    return pick(r, [
        'while false; do :; done; echo $?; for z in; do :; done; echo $?; until true; do :; done; echo $?',
        'for t in 1 2 3; do false; done; echo $?; for t in 1 2 3; do true; false; true; done; echo $?',
        'for t in 1 2 3; do (exit $t); done; echo $?',
        'for t in 1 2 3; do [ $t -eq 2 ] && break; done; echo "t=$t rc=$?"',
        'for t in a b c; do for u2 in 1 2 3; do [ $u2 -eq 2 ] && continue 2; echo $t$u2; done; done',
        'for t in a b c; do for u2 in 1 2 3; do [ $t = b ] && break 2; echo $t$u2; done; done; echo end',
        'for t in a b; do for u2 in 1 2; do for w2 in x y; do [ $w2 = y ] && continue 3; echo $t$u2$w2; done; done; done',
        'for t in a b; do for u2 in 1 2; do break 5; done; echo not; done; echo end',
        'n2=0; while true; do n2=$((n2+1)); [ $n2 -ge 3 ] && break; done; echo $n2',
        'n2=0; while :; do case $n2 in 3) break;; esac; n2=$((n2+1)); done; echo $n2',
        'n2=5; while [ $n2 -gt 0 ]; do n2=$((n2-2)); [ $n2 -lt 2 ] && continue; echo $n2; done',
        'printf "%s\\n" a b c | while read -r t; do echo "got $t"; last=$t; done; echo "last=${last-unset}"',
        'last=; while read -r t; do last=$t; done <<< $\'a\\nb\'; echo "last=$last"',
        'printf "%s\\n" 1 2 3 | { s2=0; while read -r t; do s2=$((s2+t)); done; echo $s2; }',
        'for t in *.txt; do echo "$t"; done',
        'for t in "sp ace.txt" *.log; do echo "<$t>"; done',
        'for t in *.nomatch; do echo "<$t>"; done',
        'for t in "$@"; do echo "$t"; done; for t in; do echo never; done',
        'for t in a b c; do echo -n "$t,"; done; echo',
        'for ((;;)); do echo once; break; done',
        'for ((i=0,j=10; i<j; i+=3,j-=3)); do echo "$i $j"; done',
        'for t in 1 2 3; do echo $t; done | tail -n 1',
        'while read -r k v; do echo "$k=$v"; done < <(printf "a 1\\nb 2\\n")',
        'i2=0; until (( i2 >= 3 )); do echo $i2; ((i2++)); done',
        'f() { for t in 1 2 3; do [ $t -eq 2 ] && return $t; done; echo not; }; f; echo rc=$?',
        'for t in 1 2; do echo $t; done > f1; cat f1; while read -r t; do echo "r$t"; done < f1',
        'i2=0; while [ $i2 -lt 3 ]; do i2=$((i2+1)); if [ $i2 = 2 ]; then continue; fi; echo $i2; done',
        'for t in a b; do case $t in a) continue;; esac; echo $t; done',
        'for t in 1 2 3; do trap "echo trap$t" EXIT; done',
    ])


def u_function(r):
    return pick(r, [
        'v=outer; f() { local v=in; echo "$v"; g; }; g() { echo "g sees $v"; v=gset; }; f; echo "$v"',
        'v=outer; f() { v=changed; }; f; echo "$v"',
        'f() { local x; echo "[${x-unset}]"; x=1; echo "$x"; }; x=top; f; echo "$x"',
        'f() { local x=$x; x=$((x+1)); echo $x; }; x=10; f; f; echo $x',
        'f() { local a=1 b=2; echo "$a $b"; }; f; echo "${a} ${b-unset}"',
        'f() { return 3; }; f; echo $?; f || echo failed; if f; then echo t; else echo "f rc=$?"; fi',
        'f() { false; return; }; f; echo $?; g() { true; return $?; }; g; echo $?',
        'f() { return 256; }; f; echo $?; f() { return -1; }; f; echo $?; f() { return abc; }; f; echo $?',
        'fact() { local n=$1; if (( n <= 1 )); then echo 1; else echo $(( n * $(fact $((n-1))) )); fi; }; fact 5; fact 10',
        'fib() { (( $1 < 2 )) && { echo $1; return; }; echo $(( $(fib $(($1-1))) + $(fib $(($1-2))) )); }; fib 10',
        'f() { echo "$#:$1:$2"; }; f; f a; f "a b" c d',
        'f() { echo one; }; f() { echo two; }; f',
        'f() { echo hi; }; unset -f f; f 2>/dev/null; echo rc=$?',
        'function f { echo kw; }; f; function g() { echo kw2; }; g',
        'f() ( x=sub; echo $x ); x=orig; f; echo $x',
        'f() { x=changed; (x=deeper; echo $x); echo $x; }; f; echo $x',
        'f() { local x=1; g() { echo "inner sees $x"; }; g; }; f; g',
        'f() { echo "$FUNCNAME ${FUNCNAME[0]} ${#FUNCNAME[@]}"; g; }; g() { echo "${FUNCNAME[1]}"; }; f',
        'f() { local -i k=5; k+=2; echo $k; local -a la=(1 2); echo ${#la[@]}; }; f; echo ${k-unset}',
        'f() { local x=$(false); echo "rc=$?"; local y; y=$(false); echo "rc=$?"; }; f',
        'f() { local x=$(echo a b); echo "[$x]"; local z=$((1+2)); echo $z; }; f',
        'f() { echo "$1"; shift; [ $# -gt 0 ] && f "$@"; }; f a b c',
        'f() { local IFS=,; echo "$*"; }; f a b c; echo "$*"; set -- 1 2; echo "$*"',
        'f() { declare dv=1; declare -g gv=2; export ev=3; }; f; echo "${dv-unset} $gv $ev"',
        'f() { x=$1; }; x=0; f 5 | cat; echo $x',
        'f() { read -r line; echo "[$line]"; }; echo input | f; f <<< "here"',
        'f() { echo out; echo err >&2; }; f 2>/dev/null; f >/dev/null',
        'f() { cat; }; printf "a\\nb\\n" | f',
        'f() { echo "x=$x"; }; x=1 f; echo "x=${x-unset}"',
        'f() { return 7; }; f && echo yes || echo "no $?"',
        'f() { echo a; return 1; echo b; }; out=$(f); echo "$out $?"',
        'f() { eval "$1=val"; }; f myvar; echo $myvar',
        'f() { local v=1; unset v; echo "${v-gone}"; }; v=top; f; echo $v',
        'f() { local v=1; (unset v; echo "${v-gone}"); echo $v; }; f',
        'f() { v=in; }; v=out; v=tmp f; echo $v',
        'f() { echo "${1:?need arg}"; }; f 2>/dev/null; echo rc=$?; f ok',
        'f() { [ -n "$1" ] || return 1; echo ok; }; f x; f; echo rc=$?',
        'f() { exit 4; }; f; echo unreachable',
        'f() { exit 4; }; (f); echo "rc=$?"',
        'f() { exit 4; }; echo $(f); echo "rc=$?"',
        'a() { b; }; b() { c; }; c() { echo deep; return 2; }; a; echo $?',
        'f() { echo "arg count $#"; }; f $e; f "$e"; f $e $e; f ""; f $b; f "$b"',
        'type f 2>/dev/null | head -1; f() { :; }; type -t f',
    ])


def u_errexit(r):
    stmts = [
        'false; echo reached', 'false || echo handled', 'false && echo no; echo after', '! false; echo after', 'if false; then :; fi; echo after',
        'f() { false; echo in-f; }; f; echo after-f', 'f() { false; echo in-f; }; if f; then echo t; fi; echo after',
        'f() { false; echo in-f; }; f || echo failed; echo after', 'f() { false; echo in-f; }; f && echo ok; echo after',
        'x=$(false); echo after', 'echo $(false); echo after', 'x=$(false) || echo handled; echo after', 'f() { local v=$(false); echo after-local; }; f',
        'f() { local v; v=$(false); echo after-local; }; f', 'export ex=$(false); echo after', '(false; echo sub); echo after', '{ false; echo grp; }; echo after',
        'false | true; echo after', 'true | false; echo after', 'false | true && echo ok; echo after', 'while false; do :; done; echo after',
        'until true; do :; done; echo after', '[ 1 -eq 2 ]; echo after', '[[ -z x ]] && echo a; echo after', '(( 0 )); echo after', 'let 0; echo after',
        'x=0; ((x++)); echo after $x', 'x=0; ((++x)); echo after $x', 'x=1; ((x--)); echo after $x', 'set +e; false; echo reached; set -e; false; echo no',
        'trap "echo trapped \\$?" EXIT; false; echo after', 'trap "echo err-trap" ERR; false; echo after', 'trap "echo err-trap" ERR; false || true; echo after',
        'trap "echo err-trap" ERR; f() { false; }; f; echo after', 'echo "${u}"; echo after', 'echo "${u-d}"; echo after', 'echo "${u:-d}"; echo after',
        'x=$u; echo after', '(( u + 1 )); echo after', 'echo "$@"; echo after', 'echo "${arr[@]}" "${emp[@]}"; echo after', 'echo "${emp[@]}"; echo after',
        'echo "$u" 2>/dev/null; echo after', 'echo ${u:?missing} 2>/dev/null; echo after', 'echo ${u:=set}; echo "$u"; echo after',
        'false | false | true; echo "after ${PIPESTATUS[*]}"', 'true | false | true; echo "after $? ${PIPESTATUS[*]}"', '(exit 3) | (exit 4) | cat; echo "rc=$?"',
        '! true | false; echo "rc=$?"', '! (exit 3); echo "rc=$?"', 'true && false; echo after', 'true && false || echo handled; echo after',
        'false; true; echo "rc=$?"', 'f() { return 5; }; f; echo after', 'f() { return 5; }; f || echo "caught $?"; echo after', 'false & wait $!; echo "rc=$?"',
        'true; false && true; echo "reached rc=$?"', 'echo a | false; echo "rc=$?"', 'false || false; echo after', 'if ! false; then echo neg; fi; echo after',
        'for t in 1 2; do false; done; echo after', 'for t in 1 2; do false && true; done; echo after', 'while false || false; do :; done; echo after',
        'case x in x) false;; esac; echo after', 'case x in y) :;; esac; echo "after $?"', 'x=1; [ $x = 1 ] || exit 3; echo after', 'cmd_not_found_xyz 2>/dev/null; echo after',
        'exit_fn() { exit 3; }; exit_fn; echo after', 'f() { set +e; false; echo in-f; }; f; false; echo after', 'f() { false; echo in-f; }; set +e; f; set -e; echo after',
        'echo $(exit 3) done; echo after', 'echo `false` done; echo after', 'a=$(echo x; false); echo "after $a"', 'false; echo $?', '(set +e; false; echo in-sub); false; echo after',
        'true || false; echo after', 'f() { true || return 1; echo ok; }; f', 'declare dv=$(false); echo after', 'readonly rv=$(false); echo after', 'local lv=1 2>/dev/null; echo "rc=$?"',
        'x=a; [ "$x" = b ] && echo b; echo "after $?"', 'x=a; [ "$x" = b ] && echo b || echo not-b; echo after', 'test -z x || echo nonempty; echo after',
        'read -r v < /dev/null; echo "after rc=$?"', 'read -r v <<< ""; echo "after rc=$?"', 'printf "no newline" | read -r v; echo "after rc=$?"',
        'set -o | grep -q "errexit.*on"; echo $?', 'echo "$-" | tr -d "hBHim"',
    ]
    return pick(r, stmts)


def u_redirect(r):
    return pick(r, [
        'echo a > f1; echo b >> f1; cat f1',
        'echo x > f1; wc -c < f1; wc -l f1 | tr -s " "',
        '{ echo a; echo b; } > f1; cat f1',
        '( echo a; echo b ) > f1; cat f1',
        'for t in 1 2 3; do echo $t; done > f1; cat f1',
        'both() { echo out; echo err >&2; }; both 2>f1; echo ---; cat f1',
        'both() { echo out; echo err >&2; }; both >f1 2>&1; echo ---; cat f1',
        'both() { echo out; echo err >&2; }; both 2>&1 >f1 | tr a-z A-Z; echo ---; cat f1',
        'both() { echo out; echo err >&2; }; both 2>&1 | tr a-z A-Z',
        'both() { echo out; echo err >&2; }; both >/dev/null; both 2>/dev/null',
        'both() { echo out; echo err >&2; }; both &>f1; cat f1; both &>>f1; cat f1',
        'both() { echo out; echo err >&2; }; { both; } 2>&1 | cat; { both; } 2>/dev/null',
        'exec 3>f1; echo a >&3; echo b >&3; exec 3>&-; cat f1',
        'printf "l1\\nl2\\n" > f1; exec 3<f1; read -r v <&3; echo "$v"; read -r v <&3; echo "$v"; exec 3<&-',
        'printf "l1\\nl2\\n" > f1; read -r v < f1; echo "$v"; read -r v < f1; echo "$v"',
        'printf "l1\\nl2\\n" > f1; < f1 cat; cat < f1 > f2; cat f2',
        'echo keep > f1; : > f1; wc -c < f1; echo again > f1; > f1; wc -c < f1',
        'echo a > f1 > f2; echo "[$(cat f1)] [$(cat f2)]"',
        'cat f1 nonexist 2>/dev/null; echo rc=$?',
        'echo hi | tee f1 | tr a-z A-Z; cat f1',
        '[ -s f1 ] && echo nonempty || echo empty; echo x > f1; [ -s f1 ] && echo nonempty; [ -e f1 ] && echo exists; [ -f f1 ] && echo file; [ -d . ] && echo dir',
        'set -C; echo a > f1; echo b > f1 2>/dev/null; echo rc=$?; echo c >| f1; cat f1; set +C',
        'echo a > f1; echo b 1>&2 2>/dev/null; echo c 2>&1 1>&2 | cat',
        'echo hi > /nonexistent/dir/x 2>/dev/null; echo rc=$?',
        'cat < /nonexistent 2>/dev/null; echo rc=$?',
        'echo a >f1; echo $(<f1) "$(<f1)" "[$(< nonexist)]" 2>/dev/null',
        'printf "a b\\n" | { read -r x1 y1; echo "$y1 $x1"; }',
        'printf "x\\n" | while read -r t; do echo "in loop $t"; done > f1; cat f1',
        'echo a > f1; while read -r t; do echo "$t"; done < f1 > f2; cat f2',
        'exec 4>f1; for t in 1 2; do echo $t >&4; done; exec 4>&-; cat f1',
        'echo err >&2 2>f1; cat f1 | wc -c',
        'f() { cat; }; echo in > f1; f < f1; f <f1 >f2; cat f2',
        'echo out > f1 2> f2; cat f1; wc -c < f2',
        'echo a 3>&1 >&3 | cat',
        'exec 5>&1; echo viafd >&5; exec 5>&-',
        'echo to-dev-null > /dev/null; echo ok > /dev/stdout; echo err > /dev/stderr 2>/dev/null',
        'echo hi > "sp ace.txt"; cat "sp ace.txt"; echo hi > ${u:-var file.txt}; ls | tr "\\n" "|"; echo',
        'echo a > $e 2>/dev/null; echo rc=$?',
        'printf "a\\nb\\nc\\n" > f1; head -n 2 f1; tail -n 1 f1; sort -r f1 | head -1; wc -l < f1',
        'printf "3\\n1\\n2\\n" | sort -n | { read -r first; echo "$first"; cat; }',
        'echo a > f1; echo b >> f1 && echo c >> f1; cat f1 | wc -l',
        'echo "x" | cat - f1 2>/dev/null; echo rc=$?',
        'echo a; echo b >&2; echo c',
        'echo $(echo err >&2) end',
        'echo abc | { cat; echo extra; }; echo abc | ( cat; echo extra )',
        'cat <<< "in" > f1 2>&1; cat f1',
        'exec 3>f1 4>f2; echo a >&3 b >&4; exec 3>&- 4>&-; cat f1 f2',
        'echo a > f1; exec < f1; read -r v; echo "$v"',
        'echo a | cat > f1 < /dev/null; wc -c < f1',
        '{ echo a; echo b; } | { read -r t; echo "got $t"; }',
        'ls nonexist 2>&1 | wc -l; ls nonexist >/dev/null 2>&1; echo rc=$?',
    ])


def u_test(r):
    return pick(r, [
        '[[ $a == h* ]] && echo y || echo n; [[ $a == "h*" ]] && echo y || echo n; [[ $a == h?llo ]] && echo y',
        '[[ $a =~ ^h(.)l ]] && echo "${BASH_REMATCH[0]} ${BASH_REMATCH[1]}"; [[ $a =~ x ]] || echo nomatch',
        '[[ $p =~ ^/([a-z]+)/ ]] && echo "${BASH_REMATCH[1]}"; re="l+"; [[ $a =~ $re ]] && echo "${BASH_REMATCH[0]}"',
        '[[ $n -gt 5 && $n -lt 50 ]] && echo in-range; [[ $n -eq 42 || $n -eq 0 ]] && echo hit',
        '[[ -z $e ]] && echo empty; [[ -n $a ]] && echo set; [[ -z $u ]] && echo unset; [[ -n $u ]] || echo notset',
        '[[ abc < abd ]] && echo lt; [[ b > a ]] && echo gt; [[ 10 < 9 ]] && echo strlt; [[ 10 -lt 9 ]] || echo numnotlt',
        '[[ ! -e nofile ]] && echo missing; [[ -e a.txt && -f a.txt && ! -d a.txt ]] && echo regular',
        '[ "$a" = hello ] && echo eq; [ "$a" != hello ] || echo same; [ "$a" == hell ] || echo ne',
        '[ -n "$e" ] || echo e-empty; [ -z "$e" ] && echo e-empty2; [ "$e" ] || echo e-false; [ "$a" ] && echo a-true',
        '[ 1 -eq 1 -a 2 -eq 2 ] && echo both; [ 1 -eq 2 -o 2 -eq 2 ] && echo either; [ ! 1 -eq 2 ] && echo neg',
        '[ "$a" == h* ] || echo literal; [ -n ] && echo n-alone; [ ] || echo empty-test; [ "" ] || echo empty-str',
        '[ 10 -lt 9 ] || echo ok; [ 08 -eq 8 ] 2>/dev/null; echo "rc=$?"; [ 1 -eq x ] 2>/dev/null; echo "rc=$?"',
        '[[ 010 -eq 8 ]] && echo octal; [[ 1+1 -eq 2 ]] && echo arith; [[ $x+$y -eq 8 ]] && echo sum',
        '[[ "a b" == "a b" ]] && echo q; [[ a == a || b == c ]] && echo or; [[ (a == b) || (c == c) ]] && echo paren; [[ ! a == b ]] && echo neg',
        '[[ $a == $b ]] || echo ne; pt="h*"; [[ $a == $pt ]] && echo glob; [[ $a == "$pt" ]] || echo lit',
        '[[ $q == *"*"* ]] && echo star; [[ $q == *[*]* ]] && echo bracket; [[ $q == a\\*b* ]] && echo esc',
        '[[ -z "" ]] && echo e1; [[ -z ]] 2>/dev/null; echo "rc=$?"',
        'test -z "$e" && echo z; test -n "$a" && echo n; test "$x" -lt "$y" && echo lt; test a = a && echo eq',
        '[ -e a.txt ] && [ -r a.txt ] && [ -w a.txt ] && echo rw; [ -x a.txt ] || echo notx; [ -L a.txt ] || echo notlink',
        '[[ a.txt -nt b.txt ]] || echo notnewer; [[ a.txt -ef a.txt ]] && echo same',
        '[[ $a = h* ]] && echo single-eq; [[ $a != h* ]] || echo ne-glob',
        '[[ -v a ]] && echo isset; [[ -v u ]] || echo unset; [[ -v arr[1] ]] && echo elem',
        '[[ $e ]] || echo e-false; [[ $a ]] && echo a-true; [[ ! $e ]] && echo neg',
        '[[ "$s" =~ ^([A-Z])[a-z]+\\ ([A-Z]) ]] && echo "${BASH_REMATCH[1]}${BASH_REMATCH[2]} ${#BASH_REMATCH[@]}"',
        '[[ a == a ]] && [[ b == b ]] && echo both; [[ a == b ]] || [[ b == b ]] && echo chain',
        'x=5; [[ x -eq 5 ]] && echo name-eval; [[ $x -eq 5 ]] && echo val-eval; (( x == 5 )) && echo arith',
        '[ "a" \\< "b" ] && echo lt; [ "b" \\> "a" ] && echo gt',
        '[ 1 -eq 1 ] && { echo a; echo b; } || echo c',
        '[ -n "$a" ] && [ -z "$e" ] && echo both || echo no',
        'if [ "$a" = hello ] && [ "$n" -eq 42 ]; then echo both; elif [ "$a" = x ]; then echo x; else echo neither; fi',
        'if [[ $a == x* ]]; then echo x; elif [[ $a == h* ]]; then echo h; fi; if false; then :; fi; echo "rc=$?"',
        'if :; then :; fi; echo $?; if false; then echo no; elif false; then echo no; else echo else; fi',
        'if true; then false; fi; echo $?; if false; then true; fi; echo $?; if ! true; then :; fi; echo $?',
        'if echo cond; then echo then; fi; if { echo c1; false; }; then :; else echo else; fi',
        'true && echo a || echo b; false && echo a || echo b; true || echo a && echo b; false || echo a && echo b',
        '! true; echo $?; ! false; echo $?; ! ! true; echo $?; ! echo hi; echo $?',
        'true; echo $?; false; echo $?; ! false; echo $?; (( 0 )); echo $?; (( 5 )); echo $?',
        '[ 1 = 1 ]; echo $?; [ 1 = 2 ]; echo $?; [ ]; echo $?; [[ ]] 2>/dev/null; echo $?',
        '[ a = a ] && [ b = b ]; echo $?; [ a = b ] && [ b = b ]; echo $?',
    ])


def u_printf(r):
    return pick(r, [
        'printf "%s|%5s|%-5s|%05d|%x|%o|%c|%%\\n" abc ab ab 42 255 8 xyz',
        'printf "%d %d %d\\n" 0x1f 010 -5; printf "%d\\n" "\'a"; printf "%i\\n" 12',
        'printf "%s\\n"; printf "%s %s\\n" a; printf "%s\\n" a b c; printf "[%s]\\n" "" x',
        'printf "%d\\n" abc 2>/dev/null; echo rc=$?; printf "%d\\n" 3.5 2>/dev/null; echo rc=$?',
        'printf "%5.2f|%.0f|%e\\n" 3.14159 2.5 1234.5; printf "%g %g\\n" 0.0001 100000',
        'printf "%b\\n" "a\\tb\\\\n"; printf "%s\\n" "a\\tb"; printf "a\\tb\\n"; printf "\\x41\\101\\u0042\\n"',
        'printf "%*d|%-*d|\\n" 5 42 5 42; printf "%.3s|%10.3s|\\n" abcdef abcdef',
        'printf "%q\\n" "a b" "it\'s" "" "x\\$y"; printf "%q\\n" plain',
        'printf "%x %X %o %u\\n" 255 255 255 -1; printf "%+d % d\\n" 5 5; printf "%#x %#o\\n" 255 8',
        'printf "%s-" a b c; echo; printf "%d-%d\\n" 1 2 3 4 5',
        'printf -- "-%s\\n" x; printf "%s\\n" -x; printf -v pv "%s-%s" a b; echo "$pv"',
        'printf "%c%c\\n" hello; printf "%c\\n" ""; printf "%5c|\\n" x',
        'printf "no newline"; printf "\\n"; printf "a\\\\b\\n"; printf "%%d\\n"; printf "100%%\\n"',
        'printf "%s\\n" "$a" "$b" "$e" "$u"; printf "%s %s\\n" $b; printf "<%s>\\n" "$@"',
        'printf "%3d|%-3d|%03d\\n" 5 5 5; printf "%d\\n" 9223372036854775807 9223372036854775808 2>/dev/null',
        'printf "%s\\n" "line1\\nline2"; printf "line1\\nline2\\n"; printf "%b" "line1\\nline2\\n"; printf "\\\\\\n"',
        'printf "%(%Y)T\\n" 0; printf "%s\\n" "$(printf "%03d" 7)"',
        'printf "\\e[0mx\\n" | od -c | head -1; printf "\\0" | od -c | head -1; printf "a\\0b" | od -c | head -1',
        'printf "%s %s %s\\n" "a b" c "d e"; printf "%10s|%-10s|\\n" right left',
        'printf "%d %s\\n" 1; printf "%s %d\\n" a; printf "%.2s\\n" é',
    ])


def u_misc(r):
    return pick(r, [
        'eval "echo \\$a"; eval \'x=1; echo $x\'; eval "$(printf "y=%s" 5)"; echo $y',
        'cmd="echo hi"; $cmd; "$cmd" 2>/dev/null; echo rc=$?; eval "$cmd there"',
        'eval "for t in 1 2; do echo \\$t; done"; eval "f() { echo ev; }"; f',
        'eval; echo rc=$?; eval ""; echo rc=$?; eval ":"; echo rc=$?; eval false; echo rc=$?; eval "exit 2"; echo no',
        'x=1; eval "x=2" ; echo $x; (eval "x=3"; echo $x); echo $x',
        'trap "echo bye" EXIT; echo main; exit 3',
        'trap "echo bye; exit 9" EXIT; echo main',
        'trap "echo sig" USR1; kill -USR1 $$; echo after',
        'trap "echo e1" EXIT; trap "echo e2" EXIT; echo main',
        'trap "echo t" EXIT; trap - EXIT; echo main; trap "echo u" EXIT; trap "" EXIT; echo end',
        'trap "echo in-sub" EXIT; (echo sub); echo main',
        'f() { trap "echo f-trap" RETURN; echo in-f; }; f; echo after',
        'exit; echo no', 'exit 3; echo no', 'false; exit', 'true; exit $?', '(exit 5); exit', 'exit 300', 'exit -1', 'exit abc 2>/dev/null',
        '(exit 3); echo $?; (exit 256); echo $?; (exit -1); echo $?',
        'echo $?; echo $?; false; echo $? $?; true; echo $?',
        'x=1; (x=2; echo $x); echo $x; { x=3; }; echo $x; ( ( x=4 ) ); echo $x',
        'cd /; echo $PWD; cd -  >/dev/null; cd /tmp; [ "$PWD" = /tmp ] && echo tmp; cd; [ "$PWD" = "$HOME" ] && echo home',
        'mkdir -p d1/d2; cd d1/d2; pwd | sed "s,.*/d1,d1,"; cd ../..; pwd | sed "s,.*/,,"; cd d1; echo "${PWD##*/}" "${OLDPWD##*/}"',
        'cd nonexist 2>/dev/null; echo rc=$?; cd; cd -P . ; echo rc=$?',
        'export EXPV=exported; env | grep "^EXPV="; (printenv EXPV); EXPV=changed printenv EXPV; echo "$EXPV"',
        'unset EXPV; export EXPV; env | grep -q "^EXPV="; echo $?; EXPV=1; export EXPV; env | grep "^EXPV="',
        'readonly ro=1; ro=2 2>/dev/null; echo "rc=$? $ro"; (ro=3) 2>/dev/null; echo "rc=$? $ro"; unset ro 2>/dev/null; echo "rc=$? $ro"',
        'declare -i di=5; di=di+2; echo $di; di=abc; echo $di; declare -x dx=1; declare -p di 2>/dev/null | head -1',
        'declare -l lo=ABC; declare -u up=abc; echo $lo $up; lo=XyZ; echo $lo',
        'declare -r dr=1; echo $dr; declare -p dr | cut -c1-20',
        'type -t echo; type -t cd; type -t nonexistent_cmd_x; type -t ls',
        'command -v echo; command -v nonexistent_cmd_x; echo rc=$?; command -v ls | sed "s,.*/,,"',
        'command echo via-command; builtin echo via-builtin; command -v cd',
        'true; :; echo $?; : ${u:=assigned}; echo $u; : > f1; wc -c < f1',
        'alias_test() { echo hi; }; alias_test; echo $?',
        'echo $((RANDOM >= 0)) $((RANDOM < 32768)); echo ${#RANDOM} | wc -c | tr -d " " | grep -q "[2-6]"; echo $?',
        'echo "$SECONDS" | grep -q "^[0-9]*$"; echo $?; echo $BASH_VERSION | grep -q "^[0-9]"; echo $?; echo "${PPID:+set}" "${UID:+set}" "${HOSTNAME:+set}"',
        'echo ${HOME:+home} ${PATH:+path} ${PWD:+pwd} ${OLDPWD-nooldpwd} ${IFS+ifs} ${LINENO+lineno} ${u+x}',
        'echo $LINENO; echo $LINENO',
        'sleep 0.01 & wait; echo "rc=$?"; (exit 3) & wait $!; echo "rc=$?"',
        'wait; echo "rc=$?"; wait 99999 2>/dev/null; echo "rc=$?"',
        'x=0; x=$((x+1)) ; echo $x; ((x+=1)); echo $x; let x+=1; echo $x; let "x = x * 2" ; echo $x',
        'set -- a b; echo $#; set +u; echo ${nope-default}; set -x 2>/dev/null; set +x; echo done',
        'set -f; echo *; set +f; echo *.txt; set -o noglob; echo *.log; set +o noglob',
        'shopt -s nullglob; echo *.nomatch end; shopt -u nullglob; echo *.nomatch end; shopt -s dotglob; touch .hid; echo .h*; shopt -u dotglob',
        'shopt -s failglob 2>/dev/null; echo *.nomatch 2>/dev/null; echo "rc=$?"; shopt -u failglob',
        'shopt -s nocaseglob; echo A.TXT; echo A.*; shopt -u nocaseglob',
        'echo *; echo .*; echo */; echo ?.txt; echo [ab].txt; echo "*"; echo \\*; echo a.*; echo [!a].txt',
        'echo * | wc -w; set -- *; echo $#; echo "$@" | tr " " "|"',
        'echo {a..c}.txt *.{txt,log}; ls *.txt *.log 2>/dev/null | tr "\\n" "|"; echo',
        'ls -1 | head -3 | tr "\\n" "|"; echo; ls -d */ 2>/dev/null | wc -l',
        'echo ${#:-} ${##} ${#-}',
        'let; echo "rc=$?"; let 1+1; echo "rc=$?"; let "a=1" "b=2"; echo $a $b',
        'echo $(( 1 )) ; echo $((  )) 2>/dev/null; echo rc=$?',
        'echo hello | grep -q hel && echo found; echo hello | grep -q l; echo $?; grep -q x /dev/null; echo rc=$?',
        'echo a b c | tr " " "\\n" | sort -r | head -2 | tr "\\n" " "; echo',
        'printf "a,b\\nc,d\\n" | while IFS=, read -r c1 c2; do echo "$c2-$c1"; done',
        'printf "k=v\\n" | { IFS== read -r k v; echo "$k:$v"; }',
        'read -r -d "" v <<< "multi"; echo "[$v]"; read -n 2 v <<< "abcd"; echo "[$v]"; read -r -s v <<< "silent"; echo "[$v]"',
        'echo "a b" | read -r f1 f2; echo "[${f1-unset}]"; shopt -s lastpipe 2>/dev/null; echo "a b" | read -r f1 f2; echo "[${f1-unset}]"',
        'read -t 0.01 v < /dev/null; echo "rc=$?"; read -t 0 v < /dev/null; echo "rc=$?"',
        'echo "${BASH_SOURCE[0]##*/}" "${0##*/}" | sed s/case.sh/SCRIPT/g',
        'source /dev/null; echo rc=$?; echo "x=7" > inc.sh; source ./inc.sh; echo $x; . ./inc.sh; echo $x',
        'echo "echo from-source \\$1; return 3" > inc.sh; source ./inc.sh arg; echo rc=$?',
        'echo "f() { echo from-inc; }" > inc.sh; . inc.sh; f; bash inc.sh 2>/dev/null; echo rc=$?',
        'bash -c "echo sub \\$0 \\$1" name arg; bash -c "exit 5"; echo rc=$?; sh -c "echo \\$0" 2>/dev/null | head -1 | sed s,.*/,,',
        'env -i A=1 /usr/bin/printenv A; env A=1 B=2 printenv B; env | grep -q "^HOME="; echo $?',
        'exec echo replaced; echo not',
        '(exec echo sub-replaced); echo after',
        'umask 022; umask; umask 077; touch um.txt; stat -c %a um.txt',
        'ulimit -n >/dev/null; echo rc=$?; hash -r; echo rc=$?; times >/dev/null; echo rc=$?',
        'jobs; echo rc=$?; fg 2>/dev/null; echo rc=$?; bg 2>/dev/null; echo rc=$?',
        'getopts "a" o 2>/dev/null; echo rc=$?; OPTIND=1; set -- -a; getopts "a" o; echo "$o rc=$?"',
        'pushd /tmp >/dev/null; popd >/dev/null; dirs | sed "s,^/.*,DIR,"; echo rc=$?',
        'wait -n 2>/dev/null; echo rc=$?',
        'echo "$(seq 1 3)"; seq 3 -1 1 | tr "\\n" " "; echo; seq 2 2 8 | wc -l; seq 0 | wc -l',
        'echo $(( $(wc -l < a.txt) )) | tr -d " "; echo $(wc -c < a.txt)',
        'basename /a/b/c.txt .txt; dirname /a/b/c.txt; basename a/b/; dirname a; dirname /; basename ""',
        'printf "%s\\n" b a c | sort | uniq | head -2; printf "a\\na\\nb\\n" | uniq -c | tr -s " "',
        'printf "a b c\\n" | cut -d" " -f2; printf "abc\\n" | cut -c2-3; echo "x:y:z" | awk -F: "{print \\$2}"',
        'echo "Hello" | sed "s/l/L/g"; echo "Hello" | sed -n "s/H\\(.*\\)/\\1/p"; echo abc | tr "a-c" "A-C"',
        'printf "1\\n2\\n3\\n" | awk "{s+=\\$1} END {print s}"; printf "a b\\n" | awk "{print \\$2, \\$1}"',
        'test -d . && echo dir; test -f nonexist || echo nofile; [ -t 0 ] || echo notty; [ -t 1 ] || echo notty-out',
        'true; (( $? == 0 )) && echo ok; false; (( $? )) && echo failed',
        'x=ab; echo ${x}c ${x}${x} $x$x "${x}"{1,2} ${x:0:1}${x:1:1}',
        'x=(1 2 3); echo ${x[@]/2/X} ${#x[@]} ${x[-1]} ${x[@]:1}',
        'a=1; b=2; echo $((a+b)) $a$b "$a$b" ${a}${b} $((a))$((b))',
        'printf "%s\\n" "$((0x10))" "$((010))" "$((2#11))" "$((1e3))" 2>/dev/null; echo rc=$?',
    ])


def u_sourcing(r):
    return pick(r, [
        'x=5\ny=$((x*2))\necho $y',
        'if true; then\n  echo a\nelse\n  echo b\nfi',
        'f() {\n  echo "in f"\n}\nf',
        'echo a;\necho b ;echo c',
        'echo a && \\\n  echo b ||\n  echo c',
        'echo a |\n  tr a-z A-Z',
        'echo a &&\n\n  echo b',
        'echo "multi\nline"\necho \'multi\nline\'',
        'x=$(\n  echo a\n  echo b\n)\necho "$x"',
        'echo $(\necho nested\n)',
        '{\n  echo a\n  echo b\n} | tr a-z A-Z',
        'case a in\n  a)\n    echo A\n    ;;\n  *)\n    echo other\n    ;;\nesac',
        'case a in a) echo A;; esac; case b in a) echo A ;; b) echo B\nesac',
        'for t in 1 2\ndo\n  echo $t\ndone',
        'while false\ndo\n  :\ndone; echo ok',
        'if true\nthen echo t\nfi',
        'if true; then echo a; fi; if false; then echo b; fi; echo c',
        'f() { echo a; }; f; f() { echo b; }; f',
        'f()\n{\n  echo brace-on-next\n}\nf',
        'f() if true; then echo if-body; fi\nf',
        'f() for t in 1 2; do echo $t; done\nf',
        'f() ( echo sub-body )\nf',
        'f() { echo a; } 2>&1; f; g() { cat; } <<< "redir-on-def"; g',
        '(echo a; echo b)',
        '( ( echo nested ) )',
        '{ echo a; }; { echo b; echo c; }',
        'echo a; # trailing comment\necho b # another\n# full line\necho c',
        'echo a #comment with "quote and $(cmd\necho b',
        'echo "#notcomment" \'#nor\' a#b \\#c',
        ': "colon with $(echo sub)"; echo $?',
        'echo a\\\n\\\nb',
        'echo one \\\n  two \\\n  three',
        'echo a;;',
        'x=1 y=2 echo "$x$y"; x=1 y=2; echo "$x$y"',
        'x=1\ny=$x; z=$y\necho $z',
        'A=1 B=2\nC=$A$B\necho $C',
        '   echo leading spaces\n\techo leading tab',
        'echo a ; echo b ;echo c;echo d',
        'echo a & echo b; wait',
        'echo "a" "b" \'c\' d\\ e',
        'time echo timed 2>/dev/null',
        'echo [a] {b} (c) 2>/dev/null; echo "(" ")"',
        'echo a >&2 | cat; echo b 2>&1 | cat',
        'if [ 1 = 1 ]; then echo a; fi; echo b',
        'echo $((1+1))$((2+2)); echo $(($((1))+$((2))))',
        'echo ${a}${a}; echo $a$a; echo ${a}$a; echo "${a}$a"',
        'echo $a:$b; echo $a/$b; echo $a.$b; echo $a-$b; echo $a_ $a\\_; echo ${a}_',
        'echo $1 $10 ${10} $#; set -- a b c d e f g h i j k; echo $1 $10 ${10} ${11}',
        'echo "$0" | sed s,.*/,,',
        'echo $-x | tr -d hB; echo $$ | grep -q "^[0-9]"; echo $?; echo $! | wc -w',
        'echo a\\tb; echo "a\\tb"; echo \'a\\tb\'; echo $\'a\\tb\'',
    ])


UNITS = [
    (14, "arith_echo", u_arith_echo),
    (8, "arith_cmd", u_arith_cmd),
    (3, "arith_if", u_arith_if),
    (5, "arith_assign", u_arith_assign),
    (3, "arith_let", u_arith_let),
    (2, "arith_for", u_arith_for),
    (5, "arith_base", u_arith_base),
    (3, "arith_index", u_arith_index),
    (16, "pexp", u_pexp),
    (6, "pexp_special", u_pexp_special),
    (6, "arrexp", u_arrexp),
    (3, "arrmut", u_arrmut),
    (8, "quoting", u_quoting),
    (4, "quoting_cmd", u_quoting_cmd),
    (7, "ifs", u_ifs),
    (6, "positional", u_positional),
    (6, "brace", u_brace),
    (6, "heredoc", u_heredoc),
    (3, "heredoc_misc", u_heredoc_misc),
    (6, "case", u_case),
    (7, "cmdsub", u_cmdsub),
    (6, "loop", u_loop),
    (3, "loop_misc", u_loop_misc),
    (7, "function", u_function),
    (9, "errexit", u_errexit),
    (7, "redirect", u_redirect),
    (6, "test", u_test),
    (3, "printf", u_printf),
    (5, "misc", u_misc),
    (4, "sourcing", u_sourcing),
]
UNIT_NAMES = [name for _, name, _ in UNITS]
UNIT_CUM = []
_total = 0
for _w, _n, _f in UNITS:
    _total += _w
    UNIT_CUM.append(_total)
UNIT_FUNCS = [f for _, _, f in UNITS]


def gen_unit(r):
    t = r.randrange(_total)
    for idx, c in enumerate(UNIT_CUM):
        if t < c:
            return UNIT_NAMES[idx], UNIT_FUNCS[idx](r)
    return UNIT_NAMES[-1], UNIT_FUNCS[-1](r)


def gen_snippet(seed, index):
    r = random.Random(f"{seed}:{index}")
    kinds = []
    units = []
    for _ in range(pick(r, [1, 1, 1, 1, 2, 2, 3, 4])):
        kind, text = gen_unit(r)
        kinds.append(kind)
        units.append(text)
    flag = pick(r, FLAGS)
    lines = list(PREAMBLE)
    if flag:
        lines.append(flag)
    lines.extend(units)
    if chance(r, 0.15):
        lines.append(pick(r, ["exit $?", "exit 3", "echo end-rc=$?"]))
    return kinds, "\n".join(lines) + "\n"


def run_case(argv, body):
    with case_dir("koa-fuzz-") as case:
        script = case.write(body)
        proc = subprocess.Popen(
            argv + [script],
            cwd=case.root,
            env=case.env(ENV, HOME=case.root),
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            start_new_session=True,
        )
        try:
            out, err = proc.communicate(timeout=TIMEOUT)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            case.reap()
            proc.communicate()
            return {"rc": None, "out": b"", "err": b"", "timeout": True}
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        norm = case.root.encode()
        return {"rc": proc.returncode, "out": out.replace(norm, b"@ROOT@"), "err": err.replace(norm, b"@ROOT@"), "timeout": False}


def differences(want, got):
    reasons = []
    if got["timeout"] and not want["timeout"]:
        return ["koa hangs"]
    if want["timeout"]:
        return []
    if PANIC.search(got["err"]) or got["rc"] == 101:
        reasons.append("koa panics")
    if want["out"] != got["out"]:
        reasons.append("stdout differs")
    if want["rc"] != got["rc"]:
        reasons.append("exit status differs")
    if bool(want["err"]) != bool(NOTICE.sub(b"", got["err"])):
        reasons.append("stderr emptiness differs")
    return reasons


def bash_rejects(body):
    with case_dir("koa-fuzz-") as case:
        return subprocess.run(["bash", "-n", case.write(body)], env=ENV, capture_output=True, timeout=TIMEOUT, check=False).returncode != 0


def reproduces(koa, body, reasons):
    for _ in range(CONFIRMATIONS):
        if differences(run_case(["bash"], body), run_case([koa], body)) != reasons:
            return False
    return True


def compare(koa, body):
    want = run_case(["bash"], body)
    if want["timeout"]:
        return "bash-timeout", want, None, []
    if INVALID.search(want["err"]) or b"case.sh: line" in want["out"]:
        return "invalid", want, None, []
    got = run_case([koa], body)
    reasons = differences(want, got)
    if reasons and got["rc"] == 2 and ARITH_PARSE.search(want["err"]):
        return "static-parse", want, got, []
    if reasons and got["rc"] == 2 and bash_rejects(body):
        return "static-parse", want, got, []
    if reasons and b"(E_UNSUPPORTED)" in got["err"]:
        return "unsupported", want, got, []
    if reasons and not reproduces(koa, body, reasons):
        return "unstable", want, got, []
    return ("fail" if reasons else "pass"), want, got, reasons


def ddmin(items, test):
    n = 2
    while len(items) >= 2:
        chunk = max(1, len(items) // n)
        reduced = False
        for start in range(0, len(items), chunk):
            cand = items[:start] + items[start + chunk:]
            if cand and test(cand):
                items = cand
                n = max(n - 1, 2)
                reduced = True
                break
        if not reduced:
            if n >= len(items):
                break
            n = min(len(items), n * 2)
    if len(items) == 1 and test([]):
        return []
    return items


def shrink(koa, body, want_reasons, budget):
    cache = {}
    probes = [0]

    core = CORE_REASONS & set(want_reasons)
    base_errors = run_case(["bash"], body)["err"].count(b"\n")

    def holds(text):
        if text in cache:
            return cache[text]
        if probes[0] >= budget:
            return False
        probes[0] += 1
        status, want, _, reasons = compare(koa, text)
        ok = status == "fail" and want["err"].count(b"\n") <= base_errors and b"allexport" not in want["out"]
        ok = ok and ("$$" in text) <= ("$$" in body)
        ok = ok and (core <= set(reasons) if core else set(reasons) == set(want_reasons))
        cache[text] = ok
        return ok

    lines = body.rstrip("\n").split("\n")
    for _ in range(2):
        before = "\n".join(lines)
        lines = ddmin(lines, lambda c: holds("\n".join(c) + "\n"))
        for idx in range(len(lines)):
            toks = re.findall(r"[;|&()]+\s*|[^\s;|&()]+\s*|\s+", lines[idx])
            if len(toks) < 2:
                continue

            def try_toks(c, idx=idx, lines=lines):
                return holds("\n".join(lines[:idx] + ["".join(c)] + lines[idx + 1:]) + "\n")

            lines[idx] = "".join(ddmin(toks, try_toks))
        lines = [ln for ln in lines if ln != ""] or lines
        if "\n".join(lines) == before:
            break
    return "\n".join(lines) + "\n"


def signature(text, reasons):
    norm = re.sub(r"\d+", "N", text)
    norm = re.sub(r"\s+", " ", norm)
    return hashlib.sha1((norm + "|" + ",".join(sorted(reasons))).encode()).hexdigest()[:12]


def fingerprint(body, reasons, want, got):
    seen = [body.encode(), ",".join(sorted(reasons)).encode()]
    for run in (want, got):
        seen += [str(run["rc"]).encode(), run["out"], run["err"]]
    return hashlib.sha1(b"\0".join(seen)).hexdigest()[:12]


def preview(run):
    return {
        "rc": run["rc"],
        "stdout": run["out"].decode("utf-8", "replace")[:600],
        "stderr_empty": not run["err"],
        "stderr": run["err"].decode("utf-8", "replace")[:200],
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("koa")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--count", type=int, default=1000)
    ap.add_argument("--start", type=int, default=0)
    ap.add_argument("--jobs", type=int, default=6)
    ap.add_argument("--shrink-limit", type=int, default=0)
    ap.add_argument("--shrink-budget", type=int, default=250)
    ap.add_argument("--no-shrink", action="store_true")
    ap.add_argument("--settled", metavar="FILE", help="known classes; a failure whose full output is in `seen` is not minimized again")
    ap.add_argument("--json", metavar="FILE")
    ap.add_argument("--show", type=int, metavar="INDEX")
    args = ap.parse_args()
    koa = os.path.abspath(args.koa) if os.path.exists(args.koa) else shutil.which(args.koa)
    if not koa:
        print(f"koa binary not found: {args.koa}", file=sys.stderr)
        return 2
    if args.show is not None:
        kinds, body = gen_snippet(args.seed, args.show)
        sys.stdout.write(body)
        return 0

    indexes = range(args.start, args.start + args.count)

    def work(i):
        kinds, body = gen_snippet(args.seed, i)
        status, want, got, reasons = compare(koa, body)
        return i, kinds, body, status, reasons, want, got

    tally = {"pass": 0, "fail": 0, "invalid": 0, "bash-timeout": 0, "static-parse": 0, "unsupported": 0, "unstable": 0}
    failures = []
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        for n, (i, kinds, body, status, reasons, want, got) in enumerate(pool.map(work, indexes), 1):
            tally[status] += 1
            if status == "fail":
                failures.append((i, kinds, body, reasons, want, got))
            if n % 1000 == 0:
                print(f"... {n}/{args.count} run, {len(failures)} failing", file=sys.stderr)

    print(f"snippets {args.count} (seed {args.seed}, start {args.start}): {tally['pass']} pass, {tally['fail']} fail, {tally['invalid']} invalid-in-bash, {tally['static-parse']} static-parse (D2), {tally['unsupported']} unsupported (D9), {tally['bash-timeout']} bash-timeout, {tally['unstable']} unstable")

    by_reason = {}
    for i, _, _, reasons, _, _ in failures:
        by_reason.setdefault(tuple(sorted(reasons)), []).append(i)
    for reasons, idxs in sorted(by_reason.items(), key=lambda kv: -len(kv[1])):
        print(f"  {len(idxs):5d} x {', '.join(reasons)}")

    settled = json.loads(pathlib.Path(args.settled).read_text(encoding="utf-8")) if args.settled else {}
    settled = {mark: sig for sig, entry in settled.items() for mark in entry.get("seen", [])}

    def minimize(item):
        i, _, body, reasons, want, got = item
        mark = fingerprint(body, reasons, want, got)
        if mark in settled:
            return i, body, reasons, want, got, mark, settled[mark]
        small = body if args.no_shrink else shrink(koa, body, reasons, args.shrink_budget)
        status, want, got, small_reasons = compare(koa, small)
        if status != "fail":
            small = body
            status, want, got, small_reasons = compare(koa, small)
        return i, small, small_reasons, want, got, mark, signature(small, small_reasons)

    classes = {}
    ordered = sorted(failures, key=lambda f: (len(f[2]), f[0]))
    if args.shrink_limit:
        ordered = ordered[: args.shrink_limit]
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        for n, (i, small, small_reasons, want, got, mark, sig) in enumerate(pool.map(minimize, ordered), 1):
            entry = classes.get(sig)
            if entry is None:
                classes[sig] = {
                    "count": 1,
                    "index": i,
                    "indices": [i],
                    "seen": [mark],
                    "reasons": small_reasons,
                    "snippet": small,
                    "bash": preview(want),
                    "koa": preview(got),
                }
            else:
                entry["count"] += 1
                entry["indices"].append(i)
                entry["seen"].append(mark)
            if n % 200 == 0:
                print(f"... shrunk {n}/{len(ordered)}", file=sys.stderr)
    shrunk = len(ordered)

    print(f"\n{len(classes)} distinct minimized reproducers (shrunk {shrunk} of {len(failures)} failing snippets)")
    for sig, entry in sorted(classes.items(), key=lambda kv: -kv[1]["count"]):
        print(f"\n=== {sig} index={entry['index']} hits={entry['count']} :: {', '.join(entry['reasons'])}")
        print(entry["snippet"], end="")
        if "bash" in entry:
            print(f"--- bash rc={entry['bash']['rc']} stderr_empty={entry['bash']['stderr_empty']}")
            print(entry["bash"]["stdout"], end="" if entry["bash"]["stdout"].endswith("\n") else "\n")
            print(f"--- koa  rc={entry['koa']['rc']} stderr_empty={entry['koa']['stderr_empty']}")
            print(entry["koa"]["stdout"], end="" if entry["koa"]["stdout"].endswith("\n") else "\n")
    if args.json:
        with open(args.json, "w", encoding="utf-8") as fh:
            json.dump(classes, fh, indent=1)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
