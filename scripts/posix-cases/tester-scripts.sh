#### reading a folder gives nothing and succeeds
mkdir d; x=$(< d); echo "$? [$x]"; x=$(< d) || echo no; x=$(< nosuch); echo $?

#### a script whose interpreter is missing cannot be executed
printf '#!/no/such/interp\necho hi\n' > s; printf '#! nosuch -x\r\n' > t; chmod +x s t
./s; echo $?; ./t; echo $?; ./s 2>&1 | grep -o 's: /no/such/interp: bad interpreter: No such file or directory'
(exec ./s); echo $?; PATH=$PWD:$PATH; s; echo $?; ./nosuch; echo $?; nosuch; echo $?

#### a here-document without its end takes the rest of the file
echo first
cat <<EOF | tr a-z A-Z; echo "next $?"
text $((1 + 1))
more

#### an unterminated here-document in -c, eval, source, stdin and -n
printf 'echo a\ncat <<X\nq' > s
"$BASH" s; echo $?; "$BASH" < s; echo $?; "$BASH" -n s; echo $?; . ./s; echo $?
"$BASH" -c 'cat <<X
hello'; echo $?; "$BASH" -c 'cat <<X; echo z'; echo $?
eval 'cat <<X
evald'; echo $?
printf 'cat <<A <<-B; echo z\nq\nA\n\tw\n' > t; "$BASH" t; echo $?
"$BASH" t 2>&1 >/dev/null | grep -o 'delimited by end-of-file .*'

#### a here-document in a substitution ends at the closing parenthesis or backtick
x=$(cat <<A
foo
A)
echo "[$x]"
y=`cat <<A
bar`
echo "[$y]"

#### an open compound after an unterminated here-document is still an error
printf 'if true; then cat <<A\nfi\n' > s; "$BASH" s; echo $?; printf 'x=$(cat <<A\nfoo\n)\n' > s; "$BASH" s; echo $?
