#### counting words uses the whole word as the key
declare -A c
for w in well-known a.b well-known x/y foo 10 08 a:b 'two words' "it's" 'say "hi"' 'a]b' 'a[b' 'back\slash' '~' '*' 'a+b' 1+1; do
  ((c[$w]++)); ((c["$w"] += 2)); let "n = 0"; c[$w]=$((c[$w] + 1)); t=$((${c[$w]} * 1)); echo "$w=${c[$w]} $t"
done
echo "${#c[@]}"

#### a key that holds a command is only a key
declare -A m; k='$(echo ran >&2)'; j='`echo ran >&2`'
((m[$k]++)); ((m["$k"]++)); m[$k]=$((m[$k] + 1)); echo $((m[$k])) $[m["$k"]] ${#m[@]}
((m[$j]++)); for ((i=m[$j]; i<2; i++)); do echo "i $i"; done; s=abc; echo "${s:m[$j]:1}" ${#m[@]}

#### quotes, spaces and expansions build a key the way a word does
declare -A m; k=v
((m["x$k y"]++, m[$k$k]++, m[p-$k]++, m['$k']++, m['a b']++, m[a b]++, m[a[1]]++, m[1+1]++, m[ $k ]++))
for key in 'xv y' vv p-v '$k' 'a b' 'a[1]' 1+1 ' v '; do echo "$key=${m[$key]}"; done
((m[$k]=5, m[$k]*=2, ++m[$k], n=m[$k]--)); echo $n ${m[v]}; [[ m[a-b] -eq 0 ]]; echo $?

#### numbered arrays still compute their subscript
a=(0 1 2 3 4 5 6 7 8 9); i=1; x=1+2; y='a[$x*2]'
echo $((a[i+1])) $((a[$i+1])) $((a["2"])) $((a["1+1"])) $((a[a[2]+1])) $((a[$x*2])) $((y)) $((a[-1])) $((a[ i ]))
((a[i]=50, a[i+1]+=5, a[$i+2]++)); echo ${a[*]}; ((a[x]--)); echo ${a[3]}

#### a numbered subscript never runs or re-reads a pasted value
a=(1 2); x=(5 6)
for i in '$(echo ran >&2)' 'x[$(echo ran >&2)]' '`echo ran >&2`'; do (echo $((a[$i])); echo no) 2>&1 | grep -c '^ran$'; done

#### double quotes disappear before the arithmetic
x=1+2; echo $(("$x"*3)) $(("1+2"*3)) $((2*"1+2")) $((1"0"+1)) $(("(" 1+2 ")" * 2)); s=abcdef; n=2; echo ${s:"$n":"2"} ${s:"1+1"*2}
for ((i="$n"; i<"4"; i++)); do echo $i; done; x=5; ((x == "5")) && echo yes; (("$x" == 5)) && echo yes
y='"3"'; (echo $((y)); echo no) 2>/dev/null; echo "rc $?"

#### a base prefix works in a loop header
n=08; for ((i=10#$n;i<10;i++)); do echo $i; done; for ((i=10#$((5)); i<7; i++)); do echo $i; done; echo $[10#$n]

#### a subscript with a side effect is computed once
i=0; a=(5 6 7); ((a[i++]++)); echo $i ${a[*]}; ((a[i++]+=2)); echo $i ${a[*]}; ((--a[i--])); echo $i ${a[*]}
i=1; a=(5 6 7); ((a[i++]+=i)); echo $i ${a[*]}; i=0; a=(5 6 7); ((a[i]=++i)); echo $i ${a[*]}; ((a[i++]=9)); echo $i ${a[*]}
declare -A m; k=0; ((m[$((k++))]++)); echo $k "${!m[@]}"
