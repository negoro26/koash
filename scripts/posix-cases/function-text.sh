#### declare -f prints a definition that a new shell can run
f() { echo "f $1"; case $1 in a) echo A;; *) echo other;; esac; }
bash -c "$(declare -f f); f a; f b"

#### declare -f keeps semicolons inside quotes and compound commands
f() { echo 'a;b' "c;d"; for i in 1 2; do echo $i; done; if true; then echo y; fi; }
text=$(declare -f f); unset -f f; eval "$text"; f

#### declare -f prints a one-line function one command per line
f() { echo hi; echo there; }; declare -f f; echo $?
g() { true && echo and || echo or; echo last; }; declare -f g
h() { sleep 0 & wait; }; declare -f h

#### declare -f of several functions and of all of them
f() { echo f; }; g() { echo g; }
declare -f g f; echo $?; text=$(declare -f); unset -f f g; eval "$text"; f; g

#### declare -f of a missing function
f() { echo f; }; declare -f nope; echo $?; declare -f nope f | tail -n 2; declare -f nope f >/dev/null; echo $?

#### declare -f carries here-documents
f() {
  cat <<A; echo between; cat <<'B'
one $1
A
two $1
B
  echo end
}
text=$(declare -f f); unset -f f; eval "$text"; f x; bash -c "$text; f y"

#### declare -f carries a here-document that starts on the last line
f() { cat; } <<E
body
E
text=$(declare -f f); unset -f f; eval "$text"; f; bash -c "$text"$'\n''f'

#### declare -f carries redirections on the body
f() { echo out; echo err >&2; } 2>/dev/null
text=$(declare -f f); unset -f f; eval "$text"; f 2>&1

#### declare -f of bodies that are not brace groups
f() ( x=2; echo "sub $x" )
g() for i in 1 2; do echo "$i"; done
function h { echo h; }
function k() if true; then echo k; fi
text=$(declare -f); bash -c "$text"$'\n''f; g; h; k'

#### declare -f in a subshell and in a function
f() { echo f; }; (g() { echo g; }; declare -f g | tail -n 2); w() { declare -f f; }; w | head -n 1; declare -F

#### type prints the same definition after its first line
f() { echo 'x;y'; [[ a == a ]] && echo z; }
type f; [ "$(type f | tail -n +2)" = "$(declare -f f)" ] && echo same
eval "$(type f | tail -n +2)"; f; command -V f | head -n 1

#### declare -F prints names only
f() { :; }; g() { :; }; declare -F; declare -F f; declare -F nope; echo $?
