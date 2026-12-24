#### extended patterns in case: every operator
shopt -s extglob
for w in "" a aa ab b abc; do
  case $w in ?(a)) echo "$w: ?";; *) echo "$w: not ?";; esac
  case $w in *(a)) echo "$w: *";; *) echo "$w: not *";; esac
  case $w in +(a|b)) echo "$w: +";; *) echo "$w: not +";; esac
  case $w in @(a|ab)) echo "$w: @";; *) echo "$w: not @";; esac
  case $w in !(a|ab)) echo "$w: !";; *) echo "$w: not !";; esac
done

#### extended patterns inside [[ ]] work with extglob off
shopt -u extglob
for w in "" a aa ab b abc; do
  [[ $w == ?(a) ]] && echo "$w: ?"
  [[ $w == *(a) ]] && echo "$w: *"
  [[ $w = +(a|b) ]] && echo "$w: +"
  [[ $w == @(a|ab) ]] && echo "$w: @"
  [[ $w == !(a|ab) ]] && echo "$w: !"
  [[ $w != +(a) ]] && echo "$w: not +"
done
true

#### extended pattern from a variable: always in [[ ]], by option in case
p='+(a|b)'
[[ aab == $p ]] && echo test
[[ aab == "$p" ]] || echo quoted
case aab in $p) echo case;; *) echo plain;; esac
shopt -s extglob
case aab in $p) echo case;; *) echo plain;; esac
case aab in "$p") echo case;; *) echo plain;; esac
w='a|b'
case a in @($w)) echo split;; *) echo whole;; esac
case a in @("$w")) echo split;; *) echo whole;; esac

#### a function parsed with extglob on follows the option when it runs
shopt -s extglob
f() { case aab in +(a|b)) echo ext;; *) echo plain;; esac; }
f
shopt -u extglob
f

#### negation with a suffix, a prefix and nesting
m() { [[ $1 == $2 ]] && echo "$1 ~ $2" || echo "$1 !~ $2"; }
m a.txt '!(*.o).txt'; m a.o '!(*.o)'; m a.o '!(*.o)*'; m foo.o '!(foo).o'
m zz '!(z)z'; m z '!(z)z'; m xyz '!(x)z'; m foobar '!(foo)bar'
m foo 'foo!(bar)'; m foobar 'foo!(bar)'; m foobarx 'foo!(bar)'
m aXbXc 'a!(X)c'; m ac 'a!(X)c'; m aXc 'a!(X)c'
m ab '!(!(ab))'; m a '!(!(ab))'; m abc '!(a!(bc))'; m abd '!(a!(bc))'
m ab '+(!(b))'; m "" '!()'; m a '!()'; m "" '!(a)'

#### empty alternatives and empty groups
m() { [[ $1 == $2 ]] && echo "$1 ~ $2" || echo "$1 !~ $2"; }
for p in '@()' '?()' '*()' '+()' '@(|a)' '@(a|)' '+(|a)' '?(@())'; do
  m "" "$p"; m a "$p"; m aa "$p"
done

#### nested groups and adjacent groups
m() { [[ $1 == $2 ]] && echo "$1 ~ $2" || echo "$1 !~ $2"; }
m ab '@(@(a)@(b))'; m abab '*(a|b|ab)'; m aab '+(a|ab)'; m abc '?(a)?(b)?(c)'
m c '?(a)?(b)?(c)'; m xaby 'x+(@(a|c)?(b))y'; m xacby 'x+(@(a|c)?(b))y'; m x '+(+(x|y)|z)'

#### brackets, escapes and plain parentheses inside a group
m() { [[ $1 == $2 ]] && echo "$1 ~ $2" || echo "$1 !~ $2"; }
m 'a)' '@(a\))'; m 'a|b' '@(a\|b)'; m a '@(a\|b)'; m ']' '@([]])'; m ')' '@([)])'; m '|' '@([|])'
m 1234 '+([0-9])'; m 12a4 '+([[:digit:]])'; m 'a(b)c' '@(a(b)c)'; m 'a(b|c)d' '@(a(b|c)d)'
m abd '@(a(b|c)d)'; m 'a|b' '@(a)|b'; m a '@(a)|b'; m '(a)' '(@(a))'; m 'aa(b)' '*(a)(b)'

#### an unterminated group is plain text
m() { [[ $1 == $2 ]] && echo "$1 ~ $2" || echo "$1 !~ $2"; }
m '@(a' '@(a'; m '*(a' '*(a'; m xa '*(a'; m '@(ab' '@(a*'; m '@(a*' '@(a*'; m 'x@(a|b' '?@(a|b'
m '@([a)' '@([a)'; m '[a' '@([a)'; m '@(a[)]' '@(a[)]'

#### quoting inside alternatives
shopt -s extglob
case 'a b' in @(a b|c)) echo blank;; esac
case 'a b' in @("a b"|c)) echo double;; esac
case 'a|b' in @('a|b')) echo single;; esac
case a in @('a|b')) echo no;; *) echo literal bar;; esac
case ')' in @(")")) echo paren;; esac
case '*' in @(\*)) echo star;; esac
case x in @(\*)) echo no;; *) echo not a star;; esac
z='a|b'
echo "${z#@(a|b)}" "${z#@("a|b")}." "${z#"@(a|b)"}" "${z#"@"(a|b)}" "${z##@('a|'|b)*(b)}."

#### trims with extended patterns
shopt -s extglob
x=aaabbbaaab
echo "${x#+(a)}" "${x##+(a)}" "${x%+(b)}" "${x%%+(a|b)}." "${x#*(a)}" "${x##!(b)}." "${x%%!(a)}." "${x%!(b)}"
f=/usr/lib/x.tar.gz
echo "${f%.@(tar.gz|zip)}" "${f%%+([!/])}" "${f##*(/|[a-z])}"
q='  sp ace '; echo "[${q##*( )}]" "[${q%%*( )}]"

#### replacements with extended patterns
shopt -s extglob
x=aaabbbaaab
echo "${x/+(b)/-}" "${x//+(a)/-}" "${x//@(aa|b)/-}" "${x/#+(a)/^}" "${x/%+(b)/$}" "${x//!(b)/-}" "${x/!(b)/-}"
v='k=v=w'; echo "${v//@(k|v)/<&>}" "${v//@(k|v)/"&"}" "${v/@(=)*/}"
p=a/b/c; echo "${p/@(a\/b)/X}" "${p/@(a/b)/X}" "${p/@("a/b")/X}" "${p//\/@(b|c)/X}"
s='foo   bar'; echo "${s//+( )/ }"

#### a pattern that matches nothing at a position still replaces
shopt -s extglob
x=aaabbbaaab e=; v=ab
echo "${x//?(b)/-}" "${x//*(b)/-}" "${v//@()/-}" "${v/@(b|)/-}"
echo "[${e//*(x)/-}]" "[${e/*(x)/-}]" "[${v/*(x)/-}]" "[${v/#*(x)/-}]" "[${v/%*(x)/-}]"

#### case conversion with extended patterns
shopt -s extglob
x=azbz; echo "${x^^@(a|z)}" "${x^?(a)}" "${x^^!(a)}"

#### extended patterns over arrays and positional parameters
shopt -s extglob
a=(a1 b2 c3); printf '<%s>' "${a[@]#@(a|b)}" "${a[@]/%@(1|3)/x}"; echo
set -- "${a[@]}"; printf '<%s>' "${@%@(1|2)}" "${*//+([0-9])/}"; echo

#### the option off keeps parameter patterns plain
p='+(a)'; x=aab y='+(a)b'
echo "${x#$p}" "${x/$p/z}" "${y#$p}"

#### extended globs: every operator
shopt -s extglob; mkdir g; cd g; : > a; : > b; : > ab; : > abab; : > a.c; : > b.c; : > .a; : > .b
for p in '?(a)b' '*(ab)' '+(a|b)' '@(a|b).c' '!(a|b)' '!(*.c)' '*.!(c)' '@(a|b|zz)' '!(!(a))' '+(!(a))' '@(a' '!()' '@()'; do echo "$p:" $p; done
echo @(a|b) !(a*) x@(a)

#### extended globs and leading dots
shopt -s extglob; mkdir g; cd g; : > a; : > ab; : > .a; : > .b; : > .ab
for p in '!(a)' '!(.a)' '.!(a)' '@(.a|ab)' '?(.)a' '*(.)a*' '+(.)a' '@(|.)a' '@(?a)' '@(*)' '@(.*|a)' '@(!(a)|.a)' '*.a' '!(x).a' '?(x).a' '@(*|x).a'; do echo "$p:" $p; done
shopt -s dotglob
for p in '!(a)' '!(.a)' '.!(a)' '@(?a)' '!(b)*' '*(.)a*'; do echo "$p:" $p; done

#### extended globs in a directory component
shopt -s extglob; mkdir -p d/a d/.h e; : > d/a/z; : > d/.h/z; : > e/z
echo @(d|e)/z @(d|e)/ d/!(a)/z d/@(a|.h)/z @(d|q)/@(a)/z @(d/a)/z

#### extended globs with nocaseglob, nullglob and noglob
shopt -s extglob nocaseglob; mkdir g; cd g; : > a.c; : > B.C
echo @(A|b).c !(A*)
shopt -s nullglob; echo x @(zz) y; shopt -u nullglob
set -f; echo @(a|b).c

#### an extended glob from a variable splits, then expands
shopt -s extglob; mkdir g; cd g; : > a; : > b; : > 'x y'
p='@(a|q) +(b)'; echo $p; echo "$p"; IFS=; q='@(x y)'; printf '<%s>\n' $q; unset IFS
for f in $(echo '@(a|q)'); do echo "$f"; done
arr=(@(a|q) !(a)); printf '<%s>\n' "${arr[@]}"
printf '<%s>\n' pre{@(a|q),b} {@(a|q),b}
v=@(a|b); echo "$v"

#### nocasematch folds inside groups
shopt -s extglob nocasematch
case AB in +(a|b)) echo folded;; esac
[[ AB == !(ab) ]] || echo negated
[[ aBC == @(A[b])+([c]) ]] && echo class
r=ABab; echo "${r//+(a)/-}" "${r#+(a)}"

#### the same words are plain characters in quotes
echo "@(a|b)" '+(a)' \@\(a\) "!(x)" a@b

#### a negated subshell at the start of a command
if !(false); then echo if; fi
!(false) && echo list; true && !(false) && echo and
! !(true); echo $?
{ !(false); echo group; }
f() { !(false) && echo function; }; f
while !(true); do echo never; done

#### a negated group and a negated pattern in [[ ]]
a=5
[[ !($a == 6) ]] && echo group
[[ $a == 5 && !( $a == 6 ) ]] && echo and
[[ ( ab == a@(b|c) ) ]] && echo paren
[[ x == !(y) ]] && echo pattern

#### operators before a parenthesis in arithmetic are not patterns
a=5 ar=(1 2 3 4)
echo $((a*(3))) $((a+(1))) $[a*(2)] "${ar[1*(2)]}" "${ar[@]:1*(1)}" "${zz:-@(a|b)}"

#### a function name may end with an operator
foo+() { echo plus; }; foo+

#### shopt turns extglob on and off
shopt extglob; shopt -s extglob; echo rc=$?; shopt extglob; shopt -q extglob; echo $?
case :$BASHOPTS: in *:extglob:*) echo listed;; esac
shopt -u extglob; shopt -p extglob
