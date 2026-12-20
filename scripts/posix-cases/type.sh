#### type -t names aliases builtins files and missing commands
alias ll='ls -la'; alias gs='git status'; alias e='echo hi'
: > x; chmod 755 x; : > file; mkdir a
(type -t 'cd') 2>/dev/null; echo rc=$?
(type -t 'pushd') 2>/dev/null; echo rc=$?
(type -t 'dirs') 2>/dev/null; echo rc=$?
(type -t 'sh') 2>/dev/null; echo rc=$?
(type -t 'python3') 2>/dev/null; echo rc=$?
(type -t 'nonexistent-command-xyz') 2>/dev/null; echo rc=$?
(type -t 'll') 2>/dev/null; echo rc=$?
(type -t './x') 2>/dev/null; echo rc=$?
(type -t './file') 2>/dev/null; echo rc=$?
(type -t './a') 2>/dev/null; echo rc=$?
(type -t 'cd' 'sh' 'nonexistent-command-xyz' 'll' './x') 2>/dev/null; echo rc=$?

#### type -a lists every alias, function, builtin and PATH file for a name
mkdir d1 d2; printf '#!/bin/sh\n' > d1/tool; cp d1/tool d2/tool; cp d1/tool d1/echo; chmod 755 d1/tool d2/tool d1/echo
(PATH="$PWD/d1:$PWD/d2"; type -a tool) | sed "s|$PWD|.|"; echo rc=$?
(PATH="$PWD/d1:$PWD/d2"; type -a echo) | sed "s|$PWD|.|"
(PATH="$PWD/d1:$PWD/d2"; type -at echo tool)
(PATH="$PWD/d1:$PWD/d2"; type -ap echo tool) | sed "s|$PWD|.|"
(PATH="$PWD/d1:$PWD/d2"; type -aP echo) | sed "s|$PWD|.|"
(PATH="$PWD/d1:$PWD/d2"; tool() { :; }; alias tool='echo aliased'; type -at tool)
(PATH="$PWD/d1:$PWD/d2"; type -a no-such-tool-xyz) 2>/dev/null; echo rc=$?
