#### declare assigns one element given as a quoted operand
declare 'a[0]=x' 'a[5+1]=w' 'a[0]+=z'; declare -p a
declare -A m; k=key
declare 'm[$k]=1' 'm["p q"]=$k' 'm["a]b"]=2' 'm[a\]c]=3' 'm["c\"]d"]=4' "m['e]f']=5"
for n in key 'p q' 'a]b' 'a]c' 'c"]d' 'e]f'; do echo "$n=${m[$n]}"; done
f() { local 'l[2]=q'; declare -p l; }; f

#### declare reads an array literal from a quoted operand when the name is an array
x=5
declare -a 'b=($x "$x y" *none "x\$y \"q\" z\\w")'; declare -p b
declare -a 'c+=(q)'; declare -a 'c+=(r)'; declare -p c
declare b='(x y)'; declare -p b
declare plain='(x y)'; declare -p plain
declare -A 'n=([k]=v)'; declare -p n
f() { local -a 'l=(x y)'; declare -p l; }; f
readonly -a 'r=(x y)'; declare -p r
declare -a 'g=(x) y'; declare -p g

#### declare and readonly refuse what is not one assignment
(export 'a[1]=5') 2>/dev/null; echo $?
(readonly 'a[1]=5') 2>/dev/null; echo $?
(declare 'a[1=5') 2>/dev/null; echo $?

#### integer and case attributes apply to every array element
declare -ai d=(1+1 2); d[3]=2+3; d[0]+=4; d+=(3*3); declare -p d
declare -u u; u=(ab cd); u[2]=ef; u+=(gh); declare -p u
declare -Au v; v[k]=xy; v[k]+=z; declare -p v
declare -Ai w; w[k]=3; w[k]+=4; declare -p w
declare -i s=2; s[0]+=3; declare -p s
declare late; declare -A late; late[k]=v; declare -p late

#### declare -p quotes the keys that need it
for k in "@" "*" "a~" "~a" "#a" "a%b" "a!b" "a?b" "a'b" 'a\b' "a]b" "a b" 'a"b' 'a$b' "a;b" "a/b" $'a\nb'; do
  unset m; declare -A m; m["$k"]=1; p=$(declare -p m); echo "$p"
  unset m; eval "$p"; [ "${m["$k"]}" = 1 ] || echo "lost $k"
done
