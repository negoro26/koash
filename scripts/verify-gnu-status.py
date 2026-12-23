#!/usr/bin/env python3
import hashlib

from verify_harness import *

require_gnu("verify-gnu-status.py")

SYSTEM_DIRS = ("/usr/bin", "/bin")
LIST = "text"
STATUS = "status"
USAGE = "usage"
SORTED = "sorted"

FILES = {
    "d/.hid": "hidden line\n",
    "ign/.ignore": "skipped\n",
    "ign/skipped": "x\n",
    "f": "".join(f"line {i}\n" for i in range(1, 21)),
    "g": "alpha\nline 3\n",
    "e": "",
    "nonl": "x\ny",
    "-x": "dash\n",
    "d/a": "one\n",
    "d/b.txt": "two line\n",
    "d/sub/c": "three\n",
    "d/sub/deep/z": "z line\n",
    "empty/.keep": "",
}

CASES = {
    "grep": [
        ("grep ne f", LIST), ("grep a f", LIST), ("grep zzz f", LIST), ("grep -v . f", LIST), ("grep -v zzz f", LIST),
        ("grep -vc . f", LIST), ("grep -c zzz f", LIST), ("grep -c line f", LIST), ("grep -c zzz e", LIST),
        ("grep -c alpha f g", LIST), ("grep -c zzz f g", LIST), ("grep -c line f g", LIST),
        ("grep -c line f missing", LIST), ("grep -c zzz f missing", LIST),
        ("grep -cH line f", LIST), ("grep -c . nonl", LIST), ("grep -c line - < f", LIST),
        ("grep -l line f g", LIST), ("grep -l zzz f", LIST), ("grep -l alpha f g", LIST),
        ("grep -l line f missing", LIST), ("grep -l zzz f missing", LIST),
        ("grep -L zzz f", LIST), ("grep -L line f", LIST), ("grep -L line f g", LIST),
        ("grep -o line f", LIST), ("grep -o zzz f", LIST), ("grep -x 'line 1' f", LIST),
        ("grep -m1 line f", LIST), ("grep -e zzz -e alpha g", LIST), ("grep -h line f g", LIST),
        ("grep -n line g", STATUS), ("grep -n zzz g", STATUS), ("grep -nv line g", STATUS),
        ("grep -nc line f", LIST), ("grep -i LINE g", LIST), ("grep -iv LINE g", LIST),
        ("grep -w lin g", LIST), ("grep -w line g", LIST), ("grep -F 'e 3' g", LIST),
        ("grep -F zzz g", LIST), ("grep -E 'a|zzz' g", LIST), ("grep -E 'zzz|qqq' g", LIST),
        ("grep ne f g", STATUS), ("grep zzz f g", STATUS), ("grep alpha f g", STATUS),
        ("grep ne f missing", STATUS), ("grep zzz f missing", STATUS), ("grep ne missing f", STATUS),
        ("grep ne missing", STATUS), ("grep -s ne missing", STATUS), ("grep -s ne missing f", STATUS), ("grep -s zzz f missing", STATUS),
        ("grep ne d", STATUS), ("grep ne f d", STATUS),
        ("grep -r zzz d", STATUS), ("grep -r line d", STATUS), ("grep -rn line d", STATUS),
        ("grep -rc line d", SORTED), ("grep -rc zzz d", SORTED), ("grep -rl line d", SORTED),
        ("grep -rl zzz d", STATUS), ("grep -r line d f", STATUS), ("grep -r line missing", STATUS),
        ("grep -r line d missing", STATUS), ("grep -r zzz d missing", STATUS), ("grep -rq line d", STATUS),
        ("grep -rq zzz d", STATUS), ("grep -r --include='*.txt' line d", STATUS),
        ("grep -r --include='*.txt' zzz d", STATUS), ("grep -r --exclude='*.txt' two d", STATUS),
        ("grep -q ne f", STATUS), ("grep -q zzz f", STATUS), ("grep -q ne f missing", STATUS),
        ("grep -q zzz f missing", STATUS), ("grep -q ne missing f", STATUS), ("grep -q zzz missing f", STATUS),
        ("grep -sq ne missing", STATUS), ("grep -q ne missing", STATUS), ("grep --silent ne f", STATUS),
        ("echo a | grep b", LIST), ("echo a | grep a", LIST), ("echo a | grep -v a", LIST),
        ("echo a | grep -c b", LIST), ("echo a | grep -c a", LIST), ("echo a | grep -q a", STATUS),
        ("echo a | grep -q b", STATUS), ("echo a | grep -l a", LIST), ("echo a | grep -l b", LIST),
        ("echo a | grep -n a", STATUS), ("echo a | grep -", LIST), ("echo a | grep a -", LIST),
        ("echo a | grep -c a -", LIST), ("echo a | grep -c a - f", LIST), ("echo a | grep -H a", STATUS),
        ("printf '' | grep a", LIST), ("printf '' | grep -c a", LIST), ("printf '' | grep -v a", LIST),
        ("printf 'a\\n\\nb\\n' | grep -c '^$'", LIST), ("printf 'a\\n\\nb\\n' | grep -v '^$'", LIST),
        ("printf 'a\\r\\nb\\r\\n' | grep -c 'a$'", LIST),
        ("grep ne < f", LIST), ("grep zzz < f", LIST), ("grep -c zzz < f", LIST), ("grep ne < missing", STATUS),
        ("cat f | grep zzz | wc -l", LIST), ("cat f | grep line | wc -l", LIST),
        ("cat f | grep -c zzz", LIST), ("cat f | grep -c line", LIST), ("cat f | grep -v line", LIST),
        ("cat f | grep zzz | cat", LIST), ("cat f g | grep alpha", LIST), ("cat f g | grep -c ne", LIST), ("cat f g | grep zzz", LIST),
        ("cat f missing | grep line | wc -l", STATUS), ("cat missing | grep line", STATUS),
        ("cat missing | grep zzz", STATUS), ("cat missing f | grep -c line", STATUS),
        ("cat f | grep line | head -n 2", LIST), ("cat f | grep zzz | head -n 2", LIST),
        ("cat f | grep line | tail -n 2", LIST), ("cat f | grep zzz | tail -n 2", LIST),
        ("cat f | grep zzz | head -n 1 | wc -l", LIST), ("cat f | grep -q line", STATUS),
        ("cat f | grep -q zzz", STATUS), ("cat e | grep a", LIST), ("cat e | grep -v a", LIST),
        ("grep a f | grep zzz", LIST), ("grep line f | grep -c 1", LIST), ("grep line f | grep -c zzz", LIST),
        ("grep zzz f | grep -v a", LIST), ("grep -c line f | grep 20", LIST), ("grep -c line f | grep 21", LIST),
        ("ls | grep zzz", LIST), ("ls | grep -c f", LIST), ("ls | grep -c zzz", LIST), ("ls | grep -v .", LIST),
        ("ls | grep -q f", STATUS), ("ls | grep -q zzz", STATUS), ("ls | grep -l zzz", LIST),
        ("ls | grep -l f", LIST),
        ("ls | grep -n zzz", STATUS), ("ls d | grep -c a", LIST), ("ls d | grep -c zzz", LIST),
        ("find d | grep zzz", LIST), ("find d | grep -c b.txt", LIST), ("find d | grep -c zzz", LIST),
        ("find d | grep -q b.txt", STATUS), ("find d | grep -q zzz", STATUS),
        ("ls | grep -v . | cat", LIST), ("env | grep -c ZZZNOPE", LIST), ("env | grep ZZZNOPE", LIST),
        ("grep", USAGE), ("grep -E '(' f", USAGE), ("grep '\\(' f", USAGE), ("grep -E '[' f", USAGE),
        ("grep ne f >&-", STATUS), ("grep zzz f >&-", STATUS), ("grep -q ne f >&-", STATUS),
        ("grep -rc line f", LIST), ("grep -rl line f", LIST), ("grep -rc line d/", SORTED), ("grep -rc line .", SORTED),
        ("grep -r line f g", STATUS), ("grep -Hc line f g", LIST), ("grep -c line d", STATUS), ("grep -c line f d", LIST),
        ("grep -rc line ./d", SORTED), ("grep -rl line d f", SORTED), ("grep -rLl line d", SORTED),
        ("grep -rc line d/sub d/sub", SORTED), ("grep -c line f f", LIST), ("grep -l line f f", LIST),
        ("grep -rc zzz d f", SORTED), ("grep -qr line d", STATUS), ("grep -rq zzz d missing", STATUS),
        ("grep -z ne f", LIST), ("grep --bogus a f", STATUS), ("grep ne secret", STATUS), ("grep -c ne secret f", STATUS),
        ("grep -q ne secret f", STATUS), ("grep -rl hidden d", SORTED), ("grep -r zzz empty", STATUS),
        ("grep -rc zzz empty", SORTED), ("grep -rl line . --include=g", SORTED), ("grep -rl alpha", SORTED),
        ("grep -r alpha locked", STATUS), ("grep -r ne d locked", STATUS), ("grep -rs ne locked", STATUS),
        ("grep -lc line f g", LIST), ("grep -qc zzz f", STATUS), ("grep -ql line f", STATUS),
        ("grep -rR line d", STATUS), ("grep -R line link", STATUS), ("grep -r line link", STATUS),
        ("grep -r line link2", STATUS), ("grep -R line d", STATUS), ("grep ne -- f", LIST),
        ("grep -e ne f", LIST), ("grep -- -x f", LIST), ("grep -x dash -- -x", LIST),
        ("grep -c ne f -", STATUS), ("grep -H ne g", STATUS), ("grep ne link", STATUS),
        ("grep ne dangling", STATUS), ("grep -i NE g", LIST), ("grep -ic NE g", LIST),
        ("grep -vl line g", LIST), ("grep -v -c line f g", LIST), ("grep -wc line f g", LIST),
        ("grep -Fc line f", LIST), ("grep -Ec 'line|zzz' f", LIST), ("grep -Gc 'li\\(n\\)e' f", LIST),
        ("grep -Pc 'li.e' f", LIST),
    ],
    "cat": [
        ("cat f", LIST), ("cat missing", STATUS), ("cat f missing", LIST), ("cat missing f", LIST),
        ("cat d", STATUS), ("cat f d g", LIST), ("cat < f", LIST), ("cat e", LIST), ("cat nonl", LIST),
        ("cat -- -x", LIST), ("cat -", STATUS), ("cat - < f", LIST), ("echo hi | cat", LIST),
        ("echo hi | cat -", LIST), ("cat f g", LIST), ("cat f f", LIST), ("cat -n g", LIST),
        ("cat -s f", LIST), ("cat -A g", LIST), ("cat --bogus f", STATUS), ("cat nonl g", LIST),
        ("cat f > out; cat out", LIST), ("cat f > /dev/full", STATUS), ("cat < missing", STATUS),
        ("cat -r g", LIST), ("cat --raw nonl", LIST), ("cat -L 2:3 g", STATUS),
        ("cat secret", STATUS), ("cat missing | wc -l", STATUS), ("cat f missing | wc -l", STATUS),
        ("cat missing | cat", STATUS), ("cat missing missing2", STATUS), ("cat f >&-", STATUS),
    ],
    "head": [
        ("head -n 3 f", LIST), ("head -n 3 missing", STATUS), ("head -n 3 f missing", LIST),
        ("head -n 3 missing f", LIST), ("head e", LIST), ("head -n 0 f", LIST), ("head f", LIST),
        ("head -n 100 g", LIST), ("head -c 5 f", LIST), ("head -n 2 f g", LIST), ("head -q -n 2 f g", LIST),
        ("head -n 3 d", STATUS), ("head -n 2 < f", LIST), ("echo hi | head -n 1", LIST),
        ("cat f | head -n 2", LIST), ("head -n x f", USAGE), ("head -n", USAGE), ("head --bogus f", STATUS),
        ("head -3 f", LIST), ("head -n -2 g", LIST), ("head -z f", LIST), ("head -n 2 secret", STATUS),
        ("head -n 3 nonl", LIST),
    ],
    "tail": [
        ("tail -n 3 f", LIST), ("tail -n 3 missing", STATUS), ("tail -n 3 f missing", LIST),
        ("tail -n 3 missing f", LIST), ("tail e", LIST), ("tail -n 0 f", LIST), ("tail f", LIST),
        ("tail -n +19 f", LIST), ("tail -n +100 f", LIST), ("tail -c 5 f", LIST), ("tail -n 2 f g", LIST),
        ("tail -q -n 2 f g", LIST), ("tail -n 3 d", STATUS), ("tail -n 2 < f", LIST),
        ("echo hi | tail -n 1", LIST), ("cat f | tail -n 2", LIST), ("tail -n x f", USAGE),
        ("tail -n", USAGE), ("tail --bogus f", STATUS), ("tail -3 f", LIST), ("tail -n 2 secret", STATUS),
        ("tail -n 1 nonl", LIST),
    ],
    "ls": [
        ("ls", SORTED), ("ls d", SORTED), ("ls missing", STATUS), ("ls f missing", STATUS), ("ls -a", SORTED),
        ("ls -1 d", SORTED), ("ls f", LIST), ("ls -A d", SORTED), ("ls -R d", LIST), ("ls -l d", LIST),
        ("ls -R d | cat", LIST), ("ls -R d > out; cat out", LIST), ("ls -AR d", LIST), ("ls d empty", LIST),
        ("ls -r d f g", LIST), ("ls d missing f", LIST), ("ls d d/sub | grep :", LIST), ("ls -d d empty", LIST),
        ("ls -l missing", STATUS), ("ls d/sub", SORTED), ("ls empty", SORTED), ("ls -a empty", SORTED),
        ("ls f g", SORTED), ("ls d f", LIST), ("ls locked", STATUS), ("ls locked/x", STATUS),
        ("ls -d d", LIST), ("ls --bogus", STATUS), ("ls -X d", SORTED), ("ls d/*", LIST),
        ("ls ''", STATUS), ("ls -t d", STATUS), ("ls nomatch*", STATUS), ("ls missing | wc -l", STATUS),
        ("ls f missing | wc -l", STATUS), ("ls > /dev/full", STATUS), ("ls >&-", STATUS),
    ],
    "stat": [
        ("stat f", STATUS), ("stat missing", STATUS), ("stat f missing", STATUS), ("stat missing f", STATUS),
        ("stat d", STATUS), ("stat", USAGE), ("stat -c %s f", LIST), ("stat -L link", STATUS),
        ("stat dangling", STATUS), ("stat -L dangling", STATUS), ("stat --bogus f", STATUS),
        ("stat f d", STATUS), ("stat ''", STATUS), ("stat f | head -n 2 | cut -c1-24", LIST),
        ("stat f d missing | grep -c Inode", LIST), ("stat f > out; grep -c Modify out; rm out", LIST),
        ("stat link | head -n 1", LIST),
    ],
    "find": [
        ("find d", SORTED), ("find missing", STATUS), ("find d -name zzz", SORTED), ("find d -type f", SORTED),
        ("find d -type d", SORTED), ("find . -maxdepth 1 -name f", SORTED), ("find d missing", STATUS),
        ("find d -name 'b*'", SORTED), ("find d -iname 'B*'", SORTED), ("find d -maxdepth 1", SORTED),
        ("find d -maxdepth 0", SORTED), ("find empty", SORTED), ("find f", SORTED), ("find f d", SORTED),
        ("find d -name sub -type d", SORTED), ("find . -bogus", STATUS), ("find d -maxdepth x", USAGE),
        ("find d -type x", USAGE), ("find locked", SORTED), ("find missing | wc -l", STATUS),
        ("find d -name zzz | wc -l", STATUS), ("find d -name zzz | grep -c .", STATUS), ("find -L link", STATUS),
        ("find d -empty", SORTED), ("find d -delete", STATUS), ("find d -name a -print", SORTED),
        ("find . -type f", SORTED), ("find . -name '.*'", SORTED), ("find ign", SORTED),
        ("find ign -name skipped | cat", SORTED), ("find d -iname 'A*' -name 'a*'", SORTED),
        ("find d -name 'A*' -iname 'a*'", SORTED), ("find link", SORTED), ("find link2", SORTED),
        ("find link2 -type d", SORTED), ("find link -type f", SORTED), ("find d --hidden", STATUS),
    ],
    "ps": [
        ("ps >/dev/null", STATUS), ("ps -p $$ >/dev/null", STATUS), ("ps -p 99999999 >/dev/null", STATUS),
        ("ps --bogus 2>/dev/null", STATUS), ("ps -eo pid | grep -c .", STATUS),
        ("ps | wc -l >/dev/null", STATUS),
    ],
    "kill": [
        ("kill -0 $$", STATUS), ("kill -0 99999999", STATUS), ("kill -l >/dev/null", STATUS),
        ("kill -0 abc", USAGE), ("kill -0 $$ 99999999", STATUS), ("kill -0 99999999 99999998", STATUS), ("kill -s 0 $$", STATUS), ("kill -0 99999999 $$", STATUS),
        ("kill -CONT $$", STATUS), ("kill -NOPE $$", STATUS), ("kill -0", USAGE), ("kill", USAGE),
    ],
    "mkdir": [
        ("mkdir n1", STATUS), ("mkdir d", STATUS), ("mkdir -p d", STATUS), ("mkdir a/b/c", STATUS),
        ("mkdir -p a/b/c", STATUS), ("mkdir f/x", STATUS), ("mkdir -p f/x", STATUS), ("mkdir n1 d n2", STATUS),
        ("mkdir -p n1 d n2", STATUS), ("mkdir", USAGE), ("mkdir -m 755 n3", STATUS), ("mkdir -v n4", STATUS),
        ("mkdir ''", STATUS), ("mkdir -p ''", STATUS), ("mkdir f", STATUS), ("mkdir locked/x", STATUS),
        ("mkdir -p link2/x", STATUS), ("mkdir d/", STATUS), ("mkdir -p d/", STATUS), ("mkdir n9/", STATUS), ("mkdir link", STATUS), ("mkdir --bogus x", STATUS),
    ],
    "rm": [
        ("rm e", STATUS), ("rm missing", STATUS), ("rm -f missing", STATUS), ("rm d", STATUS), ("rm -r d", STATUS),
        ("rm -rf missing", STATUS), ("rm -d d", STATUS), ("rm -d empty/.keep", STATUS), ("rm f missing g", STATUS),
        ("rm missing f g", STATUS), ("rm", USAGE), ("rm -f", STATUS), ("rm -r missing", STATUS),
        ("rm -r .", STATUS), ("rm -r ..", STATUS), ("rm -rf d/sub", STATUS), ("rm -v e", STATUS),
        ("rm -rf link", STATUS), ("rm d/", STATUS), ("rm -r d/", STATUS), ("rm -r f/", STATUS), ("rm f/", STATUS), ("rm link dangling", STATUS), ("rm -f e missing", STATUS), ("rm ''", STATUS),
        ("rm -f ''", STATUS), ("rm locked/x", STATUS), ("rm -r locked", STATUS), ("rm -rf locked", STATUS),
        ("rm -i e < /dev/null", STATUS), ("rm --bogus e", STATUS), ("rm -R d", STATUS), ("rm -- -x", STATUS),
    ],
    "cp": [
        ("cp f h", STATUS), ("cp missing h", STATUS), ("cp f g", STATUS), ("cp d x", STATUS), ("cp -r d x", STATUS),
        ("cp f g empty", STATUS), ("cp f", USAGE), ("cp", USAGE), ("cp f f", STATUS), ("cp -n f g", STATUS),
        ("cp -n f h", STATUS), ("cp f missingdir/x", STATUS), ("cp -r d d/sub", STATUS), ("cp -f f g", STATUS),
        ("cp f f2 f3", STATUS), ("cp f missing g empty", STATUS), ("cp -p f h", STATUS), ("cp -v f h", STATUS),
        ("cp -r d empty", STATUS), ("cp -r missing x", STATUS), ("cp link h", STATUS), ("cp dangling h", STATUS),
        ("cp secret h", STATUS), ("cp f locked/x", STATUS), ("cp -a f h", STATUS), ("cp --bogus f h", STATUS),
        ("cp f empty/", STATUS), ("cp f g/", STATUS), ("cp -r d/ x", STATUS), ("cp -r d/. x", STATUS),
        ("cp -n -f f g", STATUS), ("cp -f -n f g", STATUS), ("cp -nf f g h empty", STATUS), ("cp -rnf d/sub empty", STATUS),
        ("cp f f.bak; cat f.bak", LIST), ("cp -r d x; ls x", SORTED),
    ],
    "mv": [
        ("mv f h", STATUS), ("mv missing h", STATUS), ("mv f g", STATUS), ("mv -n f g", STATUS), ("mv -n f h", STATUS),
        ("mv f g empty", STATUS), ("mv f", USAGE), ("mv", USAGE), ("mv f f", STATUS), ("mv d d/sub", STATUS),
        ("mv f missingdir/x", STATUS), ("mv d x", STATUS), ("mv f missing g empty", STATUS), ("mv -f f g", STATUS),
        ("mv -v f h", STATUS), ("mv d f", STATUS), ("mv f d", STATUS), ("mv link h", STATUS),
        ("mv f locked/x", STATUS), ("mv --bogus f h", STATUS), ("mv f h; cat h", LIST),
    ],
    "uniq": [
        ("printf 'a\\na\\nb\\n' | uniq", LIST), ("uniq f", LIST), ("uniq missing", STATUS), ("printf '' | uniq", LIST),
        ("printf 'a\\na\\nb\\n' | uniq -c", LIST), ("printf 'a\\na\\nb\\n' | uniq -d", LIST),
        ("printf 'a\\na\\nb\\n' | uniq -u", LIST), ("uniq f g", STATUS), ("uniq f out", STATUS),
        ("uniq < missing", STATUS), ("uniq --bogus f", STATUS), ("ls | uniq", SORTED), ("ls | uniq -c | wc -l", STATUS),
        ("find d | uniq | wc -l", STATUS),
    ],
    "tee": [
        ("echo hi | tee o", LIST), ("echo hi | tee d", STATUS), ("echo hi | tee -a o", LIST),
        ("echo hi | tee missingdir/o", STATUS), ("echo hi | tee", LIST), ("echo hi | tee o p", LIST),
        ("echo hi | tee o missingdir/p", STATUS), ("echo hi | tee o; cat o", LIST), ("echo hi | tee f; cat f", LIST),
        ("echo hi | tee -a f; cat f", LIST), ("echo hi | tee -i o", LIST), ("echo hi | tee locked/x", STATUS),
        ("echo hi | tee --bogus o", STATUS), ("printf 'a\\nb\\n' | tee o | wc -l", STATUS), ("tee o < f", LIST),
        ("echo hi | tee /dev/full", STATUS),
    ],
    "test": [
        ("test -f f", STATUS), ("test -f missing", STATUS), ("test -d d", STATUS), ("test -d f", STATUS),
        ("test 1 -eq 2", STATUS), ("test 1 -eq 1", STATUS), ("test 1 -eq x", USAGE), ("test", STATUS),
        ("test ''", STATUS), ("test x", STATUS), ("test -n x", STATUS), ("test -n ''", STATUS), ("test -z x", STATUS),
        ("test -z ''", STATUS), ("test a = a", STATUS), ("test a != a", STATUS), ("test a == a", STATUS),
        ("test ! -f f", STATUS), ("test ! -f missing", STATUS), ("test -f f -a -d d", STATUS),
        ("test -f f -a -d f", STATUS), ("test -f missing -o -d d", STATUS), ("test -e f", STATUS),
        ("test -e missing", STATUS), ("test -s e", STATUS), ("test -s f", STATUS), ("test -r f", STATUS),
        ("test -r secret", STATUS), ("test -w f", STATUS), ("test -x f", STATUS), ("test -x d", STATUS),
        ("test -L link", STATUS), ("test -L f", STATUS), ("test -h link", STATUS), ("test 2 -gt 1", STATUS),
        ("test 2 -lt 1", STATUS), ("test 2 -ge 2", STATUS), ("test 2 -le 1", STATUS), ("test 2 -ne 2", STATUS),
        ("test a '<' b", STATUS), ("test b '<' a", STATUS), ("test a '>' b", STATUS), ("test f -nt g", STATUS),
        ("test f -ef f", STATUS), ("test f -ef g", STATUS), ("test -f", STATUS), ("test -f -f", STATUS),
        ("test a b", USAGE), ("test a = ", USAGE), ("test '(' -f f ')'", STATUS), ("test '(' -f f", USAGE),
        ("test ! ''", STATUS), ("test ! x", STATUS), ("test -t 9", STATUS), ("test -p f", STATUS),
        ("test -b f", STATUS), ("test -c /dev/null", STATUS), ("test -S f", STATUS), ("test -k f", STATUS),
        ("test -u f", STATUS), ("test -g f", STATUS), ("test -O f", STATUS), ("test -G f", STATUS),
        ("test -N f", STATUS), ("test --bogus", STATUS), ("test -v x", STATUS), ("test 1 -eq", USAGE),
        ("test -f f -a", USAGE), ("test ! -f f -o -f f", STATUS), ("test '' = ''", STATUS), ("test -n", STATUS),
        ("test ! -n", STATUS), ("test -f f -a ! -d f", STATUS), ("test 1 -eq 1 -a 2 -eq 2", STATUS),
        ("test 01 -eq 1", STATUS), ("test -1 -lt 0", STATUS), ("test ' 1' -eq 1", STATUS),
        ("test 99999999999999999999 -gt 1", STATUS),
    ],
    "[": [
        ("[ -f f ]", STATUS), ("[ -f missing ]", STATUS), ("[ ]", STATUS), ("[ x ]", STATUS), ("[ -f f", USAGE),
        ("[ 1 -eq 2 ]", STATUS), ("[ 1 -eq x ]", USAGE), ("[ a = a ]", STATUS), ("[ a != a ]", STATUS),
        ("[ -d d -a -f f ]", STATUS), ("[ ! -e missing ]", STATUS),
    ],
    "printf": [
        ("printf 'a\\n'", LIST), ("printf '%d\\n' x", LIST), ("printf '%d\\n' 12abc", LIST), ("printf '%s\\n'", LIST),
        ("printf", USAGE), ("printf '%q\\n' a", LIST), ("printf '%c\\n' abc", LIST), ("printf '\\\\x41\\n'", LIST),
        ("printf '%5.2f\\n' 3.14159", LIST), ("printf -- '-%s\\n' a", LIST), ("printf '%b' 'a\\\\nb'", LIST),
        ("printf '%s %s\\n' a", LIST), ("printf '%s\\n' a b c", LIST), ("printf '%x\\n' 255", LIST),
        ("printf '%d\\n' ''", LIST), ("printf '%i\\n' 3", LIST), ("printf '%z\\n' 3", LIST), ("printf '%' ", LIST),
        ("printf '%d\\n' 0x10", LIST), ("printf '%d\\n' \"'a\"", LIST), ("printf '%s' a > /dev/full", STATUS),
        ("printf '%*d\\n' 5 3", LIST), ("printf '%-5s|\\n' ab", LIST), ("printf '%e\\n' 1", LIST),
        ("printf '%d\\n' 99999999999999999999", LIST), ("printf '%u\\n' -1", LIST), ("printf '\\\\q\\n'", LIST),
        ("printf '%%\\n'", LIST), ("printf '%5%\\n'", LIST), ("printf '%.3s\\n' abcdef", LIST),
        ("printf x >&-", STATUS), ("printf '%s\\n' -- a", LIST), ("printf '%s\\n' --bogus", LIST),
    ],
    "echo": [
        ("echo hi", LIST), ("echo -n hi", LIST), ("echo -e 'a\\tb'", LIST), ("echo", LIST), ("echo -- hi", LIST),
        ("echo -E 'a\\tb'", LIST), ("echo -ne 'a\\n'", LIST), ("echo hi > /dev/full", STATUS),
        ("echo hi > missingdir/x", STATUS), ("echo hi > d", STATUS), ("echo hi >&-", STATUS), ("echo -x hi", LIST), ("echo -n", LIST),
        ("echo a b   c", LIST), ("echo -e '\\x41\\0102'", LIST), ("echo -e 'a\\cb'", LIST),
    ],
    "true": [("true", STATUS), ("true x", STATUS), ("true --bogus", STATUS), ("true | true", STATUS)],
    "false": [("false", STATUS), ("false x", STATUS), ("false --bogus", STATUS), ("false | true", STATUS),
              ("true | false", STATUS), ("false | false", STATUS)],
    "env": [
        ("env", SORTED), ("env | grep -c ZZZNOPE", LIST), ("env FOO=1 env | grep -c FOO", LIST),
        ("env true", STATUS), ("env false", STATUS), ("env nonexistentcmd", STATUS), ("env -i env", LIST),
        ("env -u HOME env | grep -c HOME", LIST), ("env --bogus", STATUS), ("env echo hi", LIST),
        ("env -i FOO=1 env", LIST), ("env ''", STATUS), ("env locked", STATUS), ("env f", STATUS),
    ],
    "pwd": [("pwd", LIST), ("pwd -L", LIST), ("pwd -P", LIST), ("pwd -x", USAGE), ("pwd extra", LIST),
            ("cd d; pwd", LIST), ("cd d/sub; pwd -P", LIST), ("cd link2; pwd", LIST)],
}

KOA_ONLY = [
    ("grep zzz f | where text == a", "0 1 0"),
    ("grep ne f | where text == zzz", "0 0 0"),
    ("grep zzz f | first", "0 1 0"),
    ("grep line f | first", "0 0 0"),
    ("grep line f | first 0", "0 0 0"),
    ("grep zzz f | count", "0 1 0"),
    ("grep zzz f | select text", "0 1 0"),
    ("grep -c zzz f | select count", "0 1 0"),
    ("grep -l zzz f | to json", "0 1 0"),
    ("cat f | grep zzz | where text == a", "0 0 1 0"),
    ("cat f | grep line | where text == zzz", "0 0 0 0"),
    ("cat f | grep zzz | first", "0 0 1 0"),
    ("ls | grep zzz | where name == a", "0 0 1 0"),
    ("ls | grep f | where name == zzz", "0 0 0 0"),
    ("ls | where name == f | grep zzz", "1 0 0 1"),
    ("grep zzz f | grep a | first", "0 1 1 0"),
    ("find d | grep zzz | first", "0 0 1 0"),
    ("cat f | grep -c zzz | select count", "0 0 1 0"),
]

ALLOW = {
    "cat -r g": "-r, --raw and -L are koa options that GNU cat rejects",
    "cat --raw nonl": "-r, --raw and -L are koa options that GNU cat rejects",
    "cat -L 2:3 g": "-r, --raw and -L are koa options that GNU cat rejects",
    "ls -a": "the table has no . and .. entries",
    "ls -a empty": "the table has no . and .. entries",
    "cp -r d d/sub": "koa refuses before copying; GNU copies part of the tree, then fails with the same status",
}

COVERED = set(CASES)
EXEMPT = {
    "patch": "a different program: /usr/bin/patch applies diffs, the builtin applies hashline edits",
    "count": "a table verb; the system program of that name is unrelated",
    "last": "a table verb; /usr/bin/last lists logins",
    "dir": "PowerShell alias of ls, which shadows coreutils dir (ls -C -b); ls is covered",
}


def system_path(name):
    for directory in SYSTEM_DIRS:
        candidate = os.path.join(directory, name)
        if os.path.isfile(candidate) and os.access(candidate, os.X_OK):
            return candidate
    return None


def fixture_root():
    root = os.path.realpath(tempfile.mkdtemp())
    for name, text in FILES.items():
        path = os.path.join(root, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as fh:
            fh.write(text)
    os.symlink("f", os.path.join(root, "link"))
    os.symlink("nowhere", os.path.join(root, "dangling"))
    os.symlink("d", os.path.join(root, "link2"))
    secret = os.path.join(root, "secret")
    with open(secret, "w") as fh:
        fh.write("hidden line\n")
    os.chmod(secret, 0)
    locked = os.path.join(root, "locked")
    os.makedirs(os.path.join(locked, "x"))
    os.chmod(locked, 0)
    return root


def unlock(root):
    for dirpath, dirs, files in os.walk(root):
        os.chmod(dirpath, 0o755)
    for dirpath, dirs, files in os.walk(root):
        for name in files:
            path = os.path.join(dirpath, name)
            if not os.path.islink(path):
                os.chmod(path, 0o644)


def snapshot(root):
    out = {}
    for dirpath, dirs, files in os.walk(root):
        for name in dirs + files:
            path = os.path.join(dirpath, name)
            rel = os.path.relpath(path, root)
            if rel.startswith(".koa") or name == ".koa":
                continue
            if os.path.islink(path):
                out[rel] = ("link", os.readlink(path))
            elif os.path.isdir(path):
                out[rel] = ("dir",)
            else:
                try:
                    with open(path, "rb") as fh:
                        out[rel] = ("file", hashlib.sha1(fh.read()).hexdigest())
                except OSError:
                    out[rel] = ("file", "unreadable")
    return out


TAIL = '\necho "::$? ${PIPESTATUS[*]}"'
ENV = dict(scrubbed_environ(), LC_ALL="C", LANG="C")
for var in ("COLUMNS", "TERM_PROGRAM"):
    ENV.pop(var, None)


ORACLE = "/usr/bin/bash"


def oracle_builtins(names):
    kinds = subprocess.run(
        [ORACLE, "-c", 'for n in "$@"; do printf "%s %s\\n" "$n" "$(type -t -- "$n")"; done', "probe", *names],
        capture_output=True, text=True, env=ENV,
    ).stdout.splitlines()
    return {line.rsplit(" ", 1)[0] for line in kinds if line.endswith(" builtin")}


def script_for(script, gnu_side):
    def swap(match):
        name = match.group(0)
        if not gnu_side or name in ORACLE_BUILTINS:
            return name
        return system_path(name) or name

    return PROGRAMS.sub(swap, script) + TAIL


def run(argv, root):
    out = run_with_case_id(argv, root, ENV, capture_output=True, text=True, errors="replace", stdin=subprocess.DEVNULL)
    body, _, tail = out.stdout.replace(root, "<root>").rpartition("::")
    codes = tail.strip()
    return body, codes, out.stderr


def judge(kind, name, g, k):
    (g_body, g_codes, _), (k_body, k_codes, _) = g, k
    g_last, k_last = g_codes.split()[-1:], k_codes.split()[-1:]
    if kind == USAGE:
        return "" if k_last == ["2"] and g_last != ["0"] else f"usage error: gnu {g_codes!r}, koa {k_codes!r}, koa must exit 2"
    if g_codes != k_codes:
        return f"status: gnu {g_codes!r}, koa {k_codes!r}"
    if kind in (LIST, SORTED):
        if name == "env":
            drop = ("PWD=", "OLDPWD=", "SHLVL=", "_=", "KOA_CASE_ID=")
            g_body = "".join(l + "\n" for l in g_body.splitlines() if not l.startswith(drop))
            k_body = "".join(l + "\n" for l in k_body.splitlines() if not l.startswith(drop))
        if kind == SORTED:
            g_body, k_body = "\n".join(sorted(g_body.splitlines())), "\n".join(sorted(k_body.splitlines()))
        if g_body != k_body:
            if len(g_body) > 160 or len(k_body) > 160:
                g_lines, k_lines = g_body.splitlines(), k_body.splitlines()
                return f"stdout lines: only gnu {[l for l in g_lines if l not in k_lines][:4]}, only koa {[l for l in k_lines if l not in g_lines][:4]}"
            return f"stdout: gnu {g_body!r}, koa {k_body!r}"
    return ""


ORACLE_BUILTINS = oracle_builtins(sorted(CASES))
PROGRAMS = re.compile(r"(?<![\w./-])(" + "|".join(re.escape(n) for n in sorted(CASES, key=len, reverse=True)) + r")(?=[ |;<>)]|$)")

candidates = sorted({n for d in SYSTEM_DIRS for n in os.listdir(d)} | set(CASES) | set(EXEMPT))
probe = subprocess.run(
    [koa, "-c", 'for n in "$@"; do k=$(type -t "$n"); [ "$k" = builtin ] && echo "$n"; done', "probe", *candidates],
    capture_output=True, text=True, env=ENV,
)
builtins = set(probe.stdout.split())
for name in sorted(builtins):
    if name not in COVERED and name not in EXEMPT:
        bad.append(f"builtin `{name}` shares its name with {system_path(name)} and has no row in CASES or EXEMPT")
for name in sorted(EXEMPT):
    if name not in builtins:
        bad.append(f"EXEMPT lists `{name}`, which is no longer a koa builtin")
for name in sorted(COVERED):
    if name not in builtins:
        bad.append(f"CASES covers `{name}`, which koa does not implement as a builtin")

standing = {}
mismatches = {}
total = 0
skipped = []
ran = set()
for name, cases in CASES.items():
    if name not in ORACLE_BUILTINS and not shutil.which(name):
        skipped.append(name)
        continue
    for script, kind in cases:
        total += 1
        ran.add(script)
        before = fixture_root(), fixture_root()
        try:
            g = run([ORACLE, "-c", script_for(script, True)], before[0])
            k = run([koa, "-c", script_for(script, False)], before[1])
            tree_g, tree_k = snapshot(before[0]), snapshot(before[1])
        finally:
            for root in before:
                unlock(root)
        verdict = judge(kind, name, g, k)
        if not verdict and tree_g != tree_k:
            only_g = sorted(set(tree_g) - set(tree_k))[:4]
            only_k = sorted(set(tree_k) - set(tree_g))[:4]
            changed = sorted(p for p in tree_g if p in tree_k and tree_g[p] != tree_k[p])[:4]
            verdict = f"tree: only gnu {only_g}, only koa {only_k}, differing {changed}"
        key = script
        if verdict:
            mismatches[key] = (name, verdict, g[2].strip()[:100], k[2].strip()[:100])
        dispose(*before)

for script, want in KOA_ONLY:
    total += 1
    root = fixture_root()
    try:
        out = run([koa, "-c", script + TAIL], root)
    finally:
        unlock(root)
    dispose(root)
    if out[1] != want:
        mismatches[script] = ("koa", f"PIPESTATUS: want {want!r}, koa {out[1]!r}", "", out[2].strip()[:100])

for script, (name, verdict, g_err, k_err) in mismatches.items():
    if script in ALLOW:
        continue
    bad.append(f"[{name}] {script!r}: {verdict}")
for script in ALLOW:
    if script in ran and script not in mismatches:
        bad.append(f"ALLOW lists {script!r}, which no longer differs from GNU: remove it")

for name in skipped:
    print(f"skipped: no system {name}")

checked = total
finish(f"checked {total} builtin invocations against the system programs", limit=None, width=300)
