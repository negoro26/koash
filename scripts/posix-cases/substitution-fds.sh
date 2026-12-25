#### a script may use any low descriptor next to a process substitution
exec 4< <(echo hi); cat <&4; exec 3< <(echo a) 5< <(echo b); cat <&3 && cat <&5; exec 4< <(echo 1; echo 2); read -u 4 x; read -u 4 y; echo "$x$y"

#### a redirection to a low descriptor leaves the substitutions of the command alone
paste <(echo a) <(echo b) 4< <(echo c); paste <(echo a) <(echo b) 5< <(echo c) 4< /dev/null; cat <(echo x) 4<&0 < /dev/null

#### two inputs read side by side
exec 4< <(seq 3) 5< <(seq 11 13); while read -r a <&4 && read -r b <&5; do echo "$a $b"; done

#### an output substitution on a descriptor the script chose
exec 4> >(cat > out; : > ready); echo hi >&4; exec 4>&-; until [[ -e ready ]]; do sleep 0.01; done; cat out

#### many substitutions at once
cat <(echo 1) <(echo 2) <(echo 3) <(echo 4) <(echo 5) <(echo 6) <(echo 7) <(echo 8) <(echo 9) <(echo 10) | tr '\n' ' '; echo; for i in 1 2 3; do cat <(echo "$i") <(cat <(echo "n$i")); done
exec 63< <(echo high); cat <(echo other) <&63; cat <&63; exec 64< /dev/null; cat <(echo one) <(echo two)
