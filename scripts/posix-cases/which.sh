#### which is the system program
type -t which
which sh
which nonexistent-cmd-xyz; echo "status $?"

#### type -P and -p replace which
type -P sh
type -P echo
type -p sh
type -p echo; echo "builtin status $?"
type -P nonexistent-cmd-xyz; echo "missing status $?"
type -p nonexistent-cmd-xyz; echo "missing status $?"
