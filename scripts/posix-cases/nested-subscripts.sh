#### a column looked up by its name
declare -A col; i=0; IFS=, read -ra head <<< 'id,name,mail'; for h in "${head[@]}"; do col[$h]=$((i++)); done; IFS=, read -ra row <<< '7,Ann,a@x'; echo "${row[col[name]]} ${row[col[mail]]}"

#### array elements as subscripts in every expansion
a=(0 1 2); b=(2 1 0); echo "${a[b[0]]} ${a[b[b[0]]]}"; a[b[0]]=new; echo "${a[*]}"; echo "${#a[b[0]]} ${a[b[0]]:1} ${a[b[0]]/n/N} ${a[b[0]]^^} ${a[b[5]]-none} ${a[b[0]]:-x}"

#### arithmetic and quotes in a subscript
a=(5 6 7); i=1; echo "${a[i]} ${a[i+1]} ${a[(i)]} ${a[$((i+1))]} ${a[a[0]-5]} ${a[${a[0]}-5]}"; unset 'a[a[0]-5]'; echo "${a[*]}"
declare -A m; k='x]y'; m[$k]=1; m["p[q"]=2; echo "${m[$k]} ${m["x]y"]} ${m["p[q"]} ${m['p[q']}"

#### compound elements with nested subscripts
b=(3 1); a=([b[0]]=x [b[1]]=y); echo "${a[1]}${a[3]} ${!a[*]}"; for x in "${a[b[0]]}" "${a[b[1]]}"; do echo "$x"; done

#### brackets outside of subscripts keep their meaning
x='a[b]c'; echo "${x#*[}" "${x%]*}" "${x//[ab]/-}" "[${x}]" ${x[0]}; [[ $x == *[bc] ]] && echo yes
