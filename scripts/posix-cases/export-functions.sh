#### export -f makes a function visible to bash and to this shell
greet() { echo "hi $1 from $0"; return 3; }
export -f greet; echo $?
bash -c 'greet a' x; echo $?
/proc/$$/exe -c 'greet b' x; echo $?

#### a function that is not exported is not visible
f() { echo f; }
bash -c f 2>/dev/null; echo $?
/proc/$$/exe -c f 2>/dev/null; echo $?

#### export -nf takes the function back
f() { echo f; }; export -f f; export -nf f; echo $?
env | grep -c BASH_FUNC; bash -c f 2>/dev/null; echo $?; f

#### export -f of names that are not functions
v=1; f() { echo f; }
export -f nope v f 2>/dev/null; echo $?; bash -c f
export -nf nope 2>/dev/null; echo $?; export -f 'a b' 2>/dev/null; echo $?

#### declare -F marks exported functions
f() { :; }; g() { :; }; export -f g
declare -F; declare -F g; declare -pF g; declare -Fx; declare -F nope; echo $?

#### declare -fx exports, and unset -f removes
f() { echo f; }; declare -fx f; declare -F; bash -c f
unset -f f; env | grep -c BASH_FUNC; f() { echo again; }; declare -F

#### a new definition of an exported function stays exported
f() { echo one; }; export -f f; f() { echo two; }; bash -c f; declare -F

#### exported functions of every shape
sub() ( echo sub; exit 4 )
function kw { echo kw; }
red() { cat; } <<< 'from here-string'
doc() { cat <<X
body $1
X
}
tail_doc() { cat; } <<X
trailing
X
one_line() { cat <<A; cat <<B; }
first
A
second
B
loop() for i in 1 2; do echo $i; done
dash-name() { echo dash; }
export -f sub kw red doc tail_doc one_line loop dash-name
for sh in bash /proc/$$/exe; do
  $sh -c 'sub; echo $?; kw; red; doc arg; tail_doc; one_line; loop; dash-name'
done

#### a function with a trailing here-document in a pipeline and a subshell
g() { cat; } <<X
in
X
g | cat; (g); echo "$(g)"

#### exported functions in subshells, pipelines and functions
f() { echo f; }
(export -f f; bash -c f; env | grep -c BASH_FUNC); env | grep -c BASH_FUNC
export -f f
(bash -c f); bash -c f | cat; echo "$(bash -c f)"; { bash -c f; } & wait
h() { bash -c f; }; h; (unset -f f; env | grep -c BASH_FUNC); declare -F

#### exported functions pass through a shell that does not name them
f() { echo f; }; export -f f
bash -c 'bash -c f'; /proc/$$/exe -c 'bash -c f; declare -F; export -nf f; env | grep -c BASH_FUNC'
bash -c '"$0" -c f' /proc/$$/exe

#### xargs and find with an exported function
work() { echo "[$1]"; }; export -f work
printf '%s\n' a b | xargs -I{} bash -c 'work {}'

#### a definition from the environment
env 'BASH_FUNC_f%%=() { echo hi; }' /proc/$$/exe -c 'f; declare -F'
env 'BASH_FUNC_f%%=() { echo hi; };' /proc/$$/exe -c 'f; declare -F'
env 'BASH_FUNC_f%%=() { echo hi; } >&2 # c' /proc/$$/exe -c 'f 2>&1; declare -F'
env 'BASH_FUNC_a-b%%=() { echo hi; }' /proc/$$/exe -c 'a-b; declare -F'
env 'BASH_FUNC_echo%%=() { printf "fake\n"; }' /proc/$$/exe -c 'echo x; builtin echo x'

#### commands after the definition are not run and the value is ignored
for tail in '; echo pwned' ' && echo pwned' ' | echo pwned' ' & echo pwned' ' &' ' || echo pwned' '; g() { :; }'; do
  env "BASH_FUNC_f%%=() { :; }$tail" /proc/$$/exe -c 'declare -F; f 2>/dev/null; echo $?' 2>/dev/null
done

#### values that are not a definition are ignored
for value in '() { echo hi' '(){ echo hi; }' '()  { echo hi; }' '() ( echo hi )' 'echo pwned' '() { :; } }' '' '() {'; do
  env "BASH_FUNC_f%%=$value" /proc/$$/exe -c 'declare -F; echo $?' 2>/dev/null
done

#### names that are not function names are ignored
for name in 'a b' 'a/b' 'if' 'x;echo pwned;y' '$(echo pwned)' 'x() { echo pwned; }; y' '' '#' '!'; do
  env "BASH_FUNC_$name%%=() { echo hi; }" /proc/$$/exe -c 'declare -F; echo $?' 2>/dev/null
done

#### only the BASH_FUNC form is a function
env 'f=() { echo hi; }' /proc/$$/exe -c 'declare -F; echo "$f"'
env 'BASH_FUNC_f()=() { echo hi; }' /proc/$$/exe -c 'declare -F; echo $?'
env 'BASH_FUNC_f=() { echo hi; }' /proc/$$/exe -c 'declare -F; echo "$BASH_FUNC_f"'

#### a refused definition gives a message and stays in the environment
env 'BASH_FUNC_f%%=() { :; }; echo pwned' /proc/$$/exe -c '/usr/bin/env | grep -c BASH_FUNC'
