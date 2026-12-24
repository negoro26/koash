#### eval and source nest deeper than functions may
n=0; x='if ((++n<3000)); then eval "$x"; fi'; eval "$x"; echo $n
echo 'if ((++n<3000)); then . ./self; fi' > self; n=0; . ./self; echo $n
f() { if (($1<300)); then echo $(f $(($1+1))); else echo deep; fi; }; f 1

#### long arithmetic chains
sum=$(printf '1+%.0s' {1..20000})1; echo $((sum)) $(($sum))
all=$(printf '1&&%.0s' {1..20000})7; echo $((all)); any=$(printf '0||%.0s' {1..20000})0; echo $((any))
last=$(printf '1,%.0s' {1..20000})9; echo $((last)); pick=$(printf '0?1:%.0s' {1..2000})5; echo $((pick))

#### chains fold from the left and stop early
a=1; echo $((10-3-2)) $((2+3*4-5)) $((100/5/2%3)) $((0&&a++||1)) $a $((1||a++&&0)) $a $((1&&0||3)) $a
echo $((0?a++:1?a+5:a++)) $((1?2:0?3:4)) $((0?2:0?3:4)) $((0?1:1?0?6:7:8)) $a
let 'b=1,b+=2,b*3'; echo $? $b; for ((i=0,s=0; i<5; s+=i>2?i:i>1?20:300, i++)); do :; done; echo $s

#### a chain that fails still runs what came before it
a=0; { let 'a++ + a++ +'; } 2> /dev/null; echo $? $a
a=0; { let 'a++, a++, a+++'; } 2> /dev/null; echo $a
a=0; { let '0 ? a++ : 1 ? (a+=5) : '; } 2> /dev/null; echo $a

#### long test chains
[[ x && x && '' || x && ! x || x ]] && echo yes; [[ x || y && '' ]] && echo first
eval "[[ $(printf "'' || %.0s" {1..20000}) x ]]" && echo long

#### an ERR trap that sets itself again does not run inside itself
t='echo err; ((++k<4)) && { trap "$t" ERR; false; }; echo out'; trap "$t" ERR; false; echo end; false; echo $k

#### an ERR trap may remove itself
trap 'echo once; trap - ERR' ERR; false; false; trap -p ERR; echo end

#### a RETURN trap does not run inside itself
g() { trap 'echo ret; g' RETURN; echo g; }; g; echo end
