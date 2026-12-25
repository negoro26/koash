#### BASH_SUBSHELL counts the subshells around a command
echo $BASH_SUBSHELL; (echo $BASH_SUBSHELL; (echo $BASH_SUBSHELL)); echo $(echo $BASH_SUBSHELL $(echo $BASH_SUBSHELL))
f() { echo f$BASH_SUBSHELL; }
f; (f); f | cat; x=$(f); echo $x; f & wait
{ f; } & wait
(f) & wait
echo $BASH_SUBSHELL & wait
{ (f); } & wait

#### BASH_SUBSHELL in pipelines and process substitutions
echo $BASH_SUBSHELL | cat; { echo $BASH_SUBSHELL; } | cat; (echo $BASH_SUBSHELL) | cat
: | while :; do echo $BASH_SUBSHELL; break; done
cat <(echo $BASH_SUBSHELL); (cat <(echo $BASH_SUBSHELL))
(: $BASHPID; echo $BASH_SUBSHELL); (: $BASHPID; echo $BASH_SUBSHELL) | cat
echo a$BASH_SUBSHELL | cat & wait

#### BASH_SUBSHELL can be set, and a child shell starts at 0
(/proc/$$/exe -c 'echo $BASH_SUBSHELL')
BASH_SUBSHELL=9; echo $BASH_SUBSHELL; (echo $BASH_SUBSHELL); echo $BASH_SUBSHELL
