#### a RETURN trap fires at the end of a sourced file
echo 'echo body' > s; trap 'echo "ret ${#FUNCNAME[@]} $LINENO"' RETURN
. ./s; echo $?
source ./s

#### set -T and a RETURN trap at the end of a sourced file
echo 'echo body' > s; set -T; trap 'echo "ret ${#FUNCNAME[@]} $LINENO"' RETURN
. ./s; f() { . ./s; echo in f; }; f; eval '. ./s'

#### a RETURN trap set in a sourced file fires for that file
echo 'trap "echo ret" RETURN; echo body' > s; . ./s; echo next; . ./s; trap - RETURN; . /dev/null; echo end

#### a RETURN trap at the end of a file that returns, fails or is missing
echo 'return 3; echo no' > a; echo false > b; echo if > c; trap 'echo ret' RETURN
. ./a; echo $?; . ./b; echo $?; . ./c 2>/dev/null; . ./nofile 2>/dev/null; echo $?

#### a RETURN trap does not fire for a sourced file that breaks a loop or exits
echo 'break; echo no' > a; echo 'exit 4' > b; trap 'echo ret' RETURN
for i in 1 2; do echo $i; . ./a; echo no; done; echo end; . ./b; echo no
