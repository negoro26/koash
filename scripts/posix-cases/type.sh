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
