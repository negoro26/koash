#### select prints a menu, reads numbers and ends at the end of input
select x in one two three; do echo "<$x|$REPLY>"; done <<<$'1\n\n  2 \n9\nabc\n3' 2>&1
echo "rc $?"

#### select with no words does nothing
select x in; do echo no; done; echo "rc $?"

#### select leaves on break and keeps the answer
select x in a b c; do break; done <<<2 2>/dev/null; echo "rc $? $x $REPLY"

#### select reads the positional parameters without in
set -- p 'q r'
select x; do echo "$x"; done <<<$'1\n2' 2>&1
select x
do echo "$x"; false; done <<<2 2>/dev/null; echo "rc $?"

#### PS3 is the prompt and an emptied REPLY prints the menu again
PS3='pick> '
select x in p q; do echo "$x"; REPLY=; done <<<$'1\n2' 2>&1

#### select lays a long menu out in columns
n=$(seq 1 30)
select x in $n; do echo $x; done <<<12 2>&1
COLUMNS=40; select x in $n; do echo $x; done <<<12 2>&1
select x in "é é" bb "a long one here" zz; do echo "$x"; break; done <<<1 2>&1
select x in a b c d e f g h i j k l; do break; done <<<1 2>&1

#### return, continue and nested loops leave a select
f() { select x in a b; do return 5; done <<<1; }; f 2>/dev/null; echo $?
for i in 1 2; do select x in a b; do continue 2; done <<<1 2>/dev/null; echo no; done; echo end

#### the body of a select reads the same input
select x in a b; do read y; echo "$x $y"; done <<<$'1\nline\n2\nother' 2>/dev/null

#### select in a pipeline and in a subshell
printf '1\n' | select x in a b; do echo "got $x"; done 2>/dev/null; echo "$? [$REPLY]"
(select x in a b; do echo "$x"; exit 4; done <<<2 2>/dev/null); echo "$? [$x]"
printf '1' | select x in a b; do echo "got $x"; done 2>/dev/null; echo $?

#### select expands its words once
n=0; select x in $((n++)) "$n"; do echo "$x $n"; done <<<$'1\n2' 2>/dev/null
