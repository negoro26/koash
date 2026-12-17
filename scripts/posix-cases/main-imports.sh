#### main-ansi-c-quoting-1
HOME=/nonexistent; export LC_ALL=C.UTF-8
(printf '[%s]' $'\a'); echo "rc=$?"
(printf '[%s]' $'\b'); echo "rc=$?"
(printf '[%s]' $'\e'); echo "rc=$?"
(printf '[%s]' $'\E'); echo "rc=$?"
(printf '[%s]' $'\f'); echo "rc=$?"
(printf '[%s]' $'\n'); echo "rc=$?"
(printf '[%s]' $'\r'); echo "rc=$?"
(printf '[%s]' $'\t'); echo "rc=$?"
(printf '[%s]' $'\v'); echo "rc=$?"
(printf '[%s]' $'\\'); echo "rc=$?"
(printf '[%s]' $'\''); echo "rc=$?"
(printf '[%s]' $'\"'); echo "rc=$?"

#### main-ansi-c-quoting-2
HOME=/nonexistent; export LC_ALL=C.UTF-8
(printf '[%s]' $'\?'); echo "rc=$?"
(printf '[%s]' $'\1'); echo "rc=$?"
(printf '[%s]' $'\12'); echo "rc=$?"
(printf '[%s]' $'\101'); echo "rc=$?"
(printf '[%s]' $'\1012'); echo "rc=$?"
(printf '[%s]' $'\0101'); echo "rc=$?"
(printf '[%s]' $'\x41'); echo "rc=$?"
(printf '[%s]' $'\x4'); echo "rc=$?"
(printf '[%s]' $'\x4g'); echo "rc=$?"
(printf '[%s]' $'\x414'); echo "rc=$?"
(printf '[%s]' $'\x'); echo "rc=$?"
(printf '[%s]' $'\xZZ'); echo "rc=$?"

#### main-ansi-c-quoting-3
HOME=/nonexistent; export LC_ALL=C.UTF-8
(printf '[%s]' $'\u00e9'); echo "rc=$?"
(printf '[%s]' $'\u20ac'); echo "rc=$?"
(printf '[%s]' $'\u41'); echo "rc=$?"
(printf '[%s]' $'\u'); echo "rc=$?"
(printf '[%s]' $'\uZZ'); echo "rc=$?"
(printf '[%s]' $'\U0001F600'); echo "rc=$?"
(printf '[%s]' $'\U41'); echo "rc=$?"
(printf '[%s]' $'\U'); echo "rc=$?"
(printf '[%s]' $'\q'); echo "rc=$?"
(printf '[%s]' $'\8'); echo "rc=$?"
(printf '[%s]' $'\ '); echo "rc=$?"
(printf '[%s]' $'\cA'); echo "rc=$?"

#### main-ansi-c-quoting-4
HOME=/nonexistent; export LC_ALL=C.UTF-8
(printf '[%s]' $'\cz'); echo "rc=$?"
(printf '[%s]' $'\c?'); echo "rc=$?"
(printf '[%s]' $'\c['); echo "rc=$?"
(printf '[%s]' $'\c\\'); echo "rc=$?"
(printf '[%s]' $'plain'); echo "rc=$?"
(printf '[%s]' $'a b'); echo "rc=$?"
(printf '[%s]' $'tab	inside'); echo "rc=$?"
(printf '[%s]' $'été 日本'); echo "rc=$?"
(printf '[%s]' $'$HOME'); echo "rc=$?"
(printf '[%s]' $'$(echo no)'); echo "rc=$?"
(printf '[%s]' $'*'); echo "rc=$?"
(printf '[%s]' $'{a,b}'); echo "rc=$?"

#### main-ansi-c-quoting-5
HOME=/nonexistent; export LC_ALL=C.UTF-8
(printf '[%s]' $'~'); echo "rc=$?"
(printf '[%s]' $'#'); echo "rc=$?"
(printf '[%s]' $'a;b'); echo "rc=$?"
(printf '[%s]' $'a|b'); echo "rc=$?"
(printf '[%s]' $'a&b'); echo "rc=$?"
(printf '[%s]' $'a>b'); echo "rc=$?"
(printf '[%s]' $'a<b'); echo "rc=$?"
(printf '[%s]' $'(x)'); echo "rc=$?"
(printf '[%s]' $'\n\n'); echo "rc=$?"
(printf '[%s]' $'a\nb\tc'); echo "rc=$?"
(printf '[%s]' $'\x41\102\u0043'); echo "rc=$?"
(printf '[%s]' $'\e[1m\e[0m'); echo "rc=$?"

#### main-ansi-c-quoting-6
HOME=/nonexistent; export LC_ALL=C.UTF-8
(printf '[%s]' a$'b'c); echo "rc=$?"
(printf '[%s]' ''$'x'); echo "rc=$?"
(printf '[%s]' $'x'$'y'); echo "rc=$?"
(printf '[%s]' $'a' $'b'); echo "rc=$?"
(printf '[%s]' "$'x'"); echo "rc=$?"
(printf '[%s]' "a $'b' c"); echo "rc=$?"
(printf '[%s]' '$'"'x'"); echo "rc=$?"
(printf '[%s]' $'a'"b"'c'); echo "rc=$?"
(printf '[%s]' $'x'y$HOME); echo "rc=$?"
(printf '[%s]' $'a\nb' c); echo "rc=$?"
(v=$'a\tb'; printf '[%s]' "$v"); echo "rc=$?"
(printf '[%s]' x=$'y'); echo "rc=$?"

#### main-ansi-c-quoting-7
HOME=/nonexistent; export LC_ALL=C.UTF-8
($'echo' hi); echo "rc=$?"
($'e'cho hi); echo "rc=$?"
(echo hi > $'f\tg'); echo "rc=$?"
(echo hi > $'a b'$'c'); echo "rc=$?"
(printf '[%s]' $'a'*); echo "rc=$?"
(printf '[%s]' $'*'); echo "rc=$?"
(printf '[%s]' $'a' && echo ok); echo "rc=$?"
(echo -n $'a\tb\n\x41\102\u0043'); echo "rc=$?"
(echo $'it\'s'); echo "rc=$?"
(printf '[%s]' $'\\'$'\''); echo "rc=$?"
(printf '[%s]' $); echo "rc=$?"
(printf '[%s]' a$); echo "rc=$?"

#### main-ansi-c-quoting-8
HOME=/nonexistent; export LC_ALL=C.UTF-8
(printf '[%s]' $'a'$); echo "rc=$?"

#### main-parameter-expansion-1
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${#set}"); echo "rc=$?"
(printf '[%s]' ${#set}); echo "rc=$?"
(printf '[%s]' x${#set}y); echo "rc=$?"
(printf '[%s]' "${set:-d}"); echo "rc=$?"
(printf '[%s]' ${set:-d}); echo "rc=$?"
(printf '[%s]' x${set:-d}y); echo "rc=$?"
(printf '[%s]' "${set-d}"); echo "rc=$?"
(printf '[%s]' ${set-d}); echo "rc=$?"
(printf '[%s]' x${set-d}y); echo "rc=$?"
(printf '[%s]' "${set:+d}"); echo "rc=$?"
(printf '[%s]' ${set:+d}); echo "rc=$?"
(printf '[%s]' x${set:+d}y); echo "rc=$?"

#### main-parameter-expansion-2
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${set+d}"); echo "rc=$?"
(printf '[%s]' ${set+d}); echo "rc=$?"
(printf '[%s]' x${set+d}y); echo "rc=$?"
(printf '[%s]' "${set:-}"); echo "rc=$?"
(printf '[%s]' ${set:-}); echo "rc=$?"
(printf '[%s]' x${set:-}y); echo "rc=$?"
(printf '[%s]' "${set-}"); echo "rc=$?"
(printf '[%s]' ${set-}); echo "rc=$?"
(printf '[%s]' x${set-}y); echo "rc=$?"
(printf '[%s]' "${set:+}"); echo "rc=$?"
(printf '[%s]' ${set:+}); echo "rc=$?"
(printf '[%s]' x${set:+}y); echo "rc=$?"

#### main-parameter-expansion-3
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${set+}"); echo "rc=$?"
(printf '[%s]' ${set+}); echo "rc=$?"
(printf '[%s]' x${set+}y); echo "rc=$?"
(printf '[%s]' "${set:-dd ee}"); echo "rc=$?"
(printf '[%s]' "${set-dd ee}"); echo "rc=$?"
(printf '[%s]' "${set:+dd ee}"); echo "rc=$?"
(printf '[%s]' "${set+dd ee}"); echo "rc=$?"
(printf '[%s]' "${set:-x-y}"); echo "rc=$?"
(printf '[%s]' ${set:-x-y}); echo "rc=$?"
(printf '[%s]' x${set:-x-y}y); echo "rc=$?"
(printf '[%s]' "${set-x-y}"); echo "rc=$?"
(printf '[%s]' ${set-x-y}); echo "rc=$?"

#### main-parameter-expansion-4
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${set-x-y}y); echo "rc=$?"
(printf '[%s]' "${set:+x-y}"); echo "rc=$?"
(printf '[%s]' ${set:+x-y}); echo "rc=$?"
(printf '[%s]' x${set:+x-y}y); echo "rc=$?"
(printf '[%s]' "${set+x-y}"); echo "rc=$?"
(printf '[%s]' ${set+x-y}); echo "rc=$?"
(printf '[%s]' x${set+x-y}y); echo "rc=$?"
(printf '[%s]' "${set:-a:b}"); echo "rc=$?"
(printf '[%s]' ${set:-a:b}); echo "rc=$?"
(printf '[%s]' x${set:-a:b}y); echo "rc=$?"
(printf '[%s]' "${set-a:b}"); echo "rc=$?"
(printf '[%s]' ${set-a:b}); echo "rc=$?"

#### main-parameter-expansion-5
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${set-a:b}y); echo "rc=$?"
(printf '[%s]' "${set:+a:b}"); echo "rc=$?"
(printf '[%s]' ${set:+a:b}); echo "rc=$?"
(printf '[%s]' x${set:+a:b}y); echo "rc=$?"
(printf '[%s]' "${set+a:b}"); echo "rc=$?"
(printf '[%s]' ${set+a:b}); echo "rc=$?"
(printf '[%s]' x${set+a:b}y); echo "rc=$?"
(printf '[%s]' "${set:-a}b}"); echo "rc=$?"
(printf '[%s]' ${set:-a}b}); echo "rc=$?"
(printf '[%s]' x${set:-a}b}y); echo "rc=$?"
(printf '[%s]' "${set-a}b}"); echo "rc=$?"
(printf '[%s]' ${set-a}b}); echo "rc=$?"

#### main-parameter-expansion-6
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${set-a}b}y); echo "rc=$?"
(printf '[%s]' "${set:+a}b}"); echo "rc=$?"
(printf '[%s]' ${set:+a}b}); echo "rc=$?"
(printf '[%s]' x${set:+a}b}y); echo "rc=$?"
(printf '[%s]' "${set+a}b}"); echo "rc=$?"
(printf '[%s]' ${set+a}b}); echo "rc=$?"
(printf '[%s]' x${set+a}b}y); echo "rc=$?"
(printf '[%s]' "${set:-*}"); echo "rc=$?"
(printf '[%s]' ${set:-*}); echo "rc=$?"
(printf '[%s]' x${set:-*}y); echo "rc=$?"
(printf '[%s]' "${set-*}"); echo "rc=$?"
(printf '[%s]' ${set-*}); echo "rc=$?"

#### main-parameter-expansion-7
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${set-*}y); echo "rc=$?"
(printf '[%s]' "${set:+*}"); echo "rc=$?"
(printf '[%s]' ${set:+*}); echo "rc=$?"
(printf '[%s]' x${set:+*}y); echo "rc=$?"
(printf '[%s]' "${set+*}"); echo "rc=$?"
(printf '[%s]' ${set+*}); echo "rc=$?"
(printf '[%s]' x${set+*}y); echo "rc=$?"
(printf '[%s]' "${set:-~}"); echo "rc=$?"
(printf '[%s]' ${set:-~}); echo "rc=$?"
(printf '[%s]' x${set:-~}y); echo "rc=$?"
(printf '[%s]' "${set-~}"); echo "rc=$?"
(printf '[%s]' ${set-~}); echo "rc=$?"

#### main-parameter-expansion-8
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${set-~}y); echo "rc=$?"
(printf '[%s]' "${set:+~}"); echo "rc=$?"
(printf '[%s]' ${set:+~}); echo "rc=$?"
(printf '[%s]' x${set:+~}y); echo "rc=$?"
(printf '[%s]' "${set+~}"); echo "rc=$?"
(printf '[%s]' ${set+~}); echo "rc=$?"
(printf '[%s]' x${set+~}y); echo "rc=$?"
(printf '[%s]' "${set:-#}"); echo "rc=$?"
(printf '[%s]' ${set:-#}); echo "rc=$?"
(printf '[%s]' x${set:-#}y); echo "rc=$?"
(printf '[%s]' "${set-#}"); echo "rc=$?"
(printf '[%s]' ${set-#}); echo "rc=$?"

#### main-parameter-expansion-9
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${set-#}y); echo "rc=$?"
(printf '[%s]' "${set:+#}"); echo "rc=$?"
(printf '[%s]' ${set:+#}); echo "rc=$?"
(printf '[%s]' x${set:+#}y); echo "rc=$?"
(printf '[%s]' "${set+#}"); echo "rc=$?"
(printf '[%s]' ${set+#}); echo "rc=$?"
(printf '[%s]' x${set+#}y); echo "rc=$?"
(printf '[%s]' "${set:--}"); echo "rc=$?"
(printf '[%s]' ${set:--}); echo "rc=$?"
(printf '[%s]' x${set:--}y); echo "rc=$?"
(printf '[%s]' "${set--}"); echo "rc=$?"
(printf '[%s]' ${set--}); echo "rc=$?"

#### main-parameter-expansion-10
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${set--}y); echo "rc=$?"
(printf '[%s]' "${set:+-}"); echo "rc=$?"
(printf '[%s]' ${set:+-}); echo "rc=$?"
(printf '[%s]' x${set:+-}y); echo "rc=$?"
(printf '[%s]' "${set+-}"); echo "rc=$?"
(printf '[%s]' ${set+-}); echo "rc=$?"
(printf '[%s]' x${set+-}y); echo "rc=$?"
(printf '[%s]' "${set:-+}"); echo "rc=$?"
(printf '[%s]' ${set:-+}); echo "rc=$?"
(printf '[%s]' x${set:-+}y); echo "rc=$?"
(printf '[%s]' "${set-+}"); echo "rc=$?"
(printf '[%s]' ${set-+}); echo "rc=$?"

#### main-parameter-expansion-11
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${set-+}y); echo "rc=$?"
(printf '[%s]' "${set:++}"); echo "rc=$?"
(printf '[%s]' ${set:++}); echo "rc=$?"
(printf '[%s]' x${set:++}y); echo "rc=$?"
(printf '[%s]' "${set++}"); echo "rc=$?"
(printf '[%s]' ${set++}); echo "rc=$?"
(printf '[%s]' x${set++}y); echo "rc=$?"
(printf '[%s]' "${set:-=}"); echo "rc=$?"
(printf '[%s]' ${set:-=}); echo "rc=$?"
(printf '[%s]' x${set:-=}y); echo "rc=$?"
(printf '[%s]' "${set-=}"); echo "rc=$?"
(printf '[%s]' ${set-=}); echo "rc=$?"

#### main-parameter-expansion-12
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${set-=}y); echo "rc=$?"
(printf '[%s]' "${set:+=}"); echo "rc=$?"
(printf '[%s]' ${set:+=}); echo "rc=$?"
(printf '[%s]' x${set:+=}y); echo "rc=$?"
(printf '[%s]' "${set+=}"); echo "rc=$?"
(printf '[%s]' ${set+=}); echo "rc=$?"
(printf '[%s]' x${set+=}y); echo "rc=$?"
(printf '[%s]' "${set:-:-}"); echo "rc=$?"
(printf '[%s]' ${set:-:-}); echo "rc=$?"
(printf '[%s]' x${set:-:-}y); echo "rc=$?"
(printf '[%s]' "${set-:-}"); echo "rc=$?"
(printf '[%s]' ${set-:-}); echo "rc=$?"

#### main-parameter-expansion-13
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${set-:-}y); echo "rc=$?"
(printf '[%s]' "${set:+:-}"); echo "rc=$?"
(printf '[%s]' ${set:+:-}); echo "rc=$?"
(printf '[%s]' x${set:+:-}y); echo "rc=$?"
(printf '[%s]' "${set+:-}"); echo "rc=$?"
(printf '[%s]' ${set+:-}); echo "rc=$?"
(printf '[%s]' x${set+:-}y); echo "rc=$?"
(printf '[%s]' "${set:-%}"); echo "rc=$?"
(printf '[%s]' ${set:-%}); echo "rc=$?"
(printf '[%s]' x${set:-%}y); echo "rc=$?"
(printf '[%s]' "${set-%}"); echo "rc=$?"
(printf '[%s]' ${set-%}); echo "rc=$?"

#### main-parameter-expansion-14
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${set-%}y); echo "rc=$?"
(printf '[%s]' "${set:+%}"); echo "rc=$?"
(printf '[%s]' ${set:+%}); echo "rc=$?"
(printf '[%s]' x${set:+%}y); echo "rc=$?"
(printf '[%s]' "${set+%}"); echo "rc=$?"
(printf '[%s]' ${set+%}); echo "rc=$?"
(printf '[%s]' x${set+%}y); echo "rc=$?"
(printf '[%s]' "${#empty}"); echo "rc=$?"
(printf '[%s]' ${#empty}); echo "rc=$?"
(printf '[%s]' x${#empty}y); echo "rc=$?"
(printf '[%s]' "${empty:-d}"); echo "rc=$?"
(printf '[%s]' ${empty:-d}); echo "rc=$?"

#### main-parameter-expansion-15
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${empty:-d}y); echo "rc=$?"
(printf '[%s]' "${empty-d}"); echo "rc=$?"
(printf '[%s]' ${empty-d}); echo "rc=$?"
(printf '[%s]' x${empty-d}y); echo "rc=$?"
(printf '[%s]' "${empty:+d}"); echo "rc=$?"
(printf '[%s]' ${empty:+d}); echo "rc=$?"
(printf '[%s]' x${empty:+d}y); echo "rc=$?"
(printf '[%s]' "${empty+d}"); echo "rc=$?"
(printf '[%s]' ${empty+d}); echo "rc=$?"
(printf '[%s]' x${empty+d}y); echo "rc=$?"
(printf '[%s]' "${empty:-}"); echo "rc=$?"
(printf '[%s]' ${empty:-}); echo "rc=$?"

#### main-parameter-expansion-16
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${empty:-}y); echo "rc=$?"
(printf '[%s]' "${empty-}"); echo "rc=$?"
(printf '[%s]' ${empty-}); echo "rc=$?"
(printf '[%s]' x${empty-}y); echo "rc=$?"
(printf '[%s]' "${empty:+}"); echo "rc=$?"
(printf '[%s]' ${empty:+}); echo "rc=$?"
(printf '[%s]' x${empty:+}y); echo "rc=$?"
(printf '[%s]' "${empty+}"); echo "rc=$?"
(printf '[%s]' ${empty+}); echo "rc=$?"
(printf '[%s]' x${empty+}y); echo "rc=$?"
(printf '[%s]' "${empty:-dd ee}"); echo "rc=$?"
(printf '[%s]' "${empty-dd ee}"); echo "rc=$?"

#### main-parameter-expansion-17
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${empty:+dd ee}"); echo "rc=$?"
(printf '[%s]' "${empty+dd ee}"); echo "rc=$?"
(printf '[%s]' "${empty:-x-y}"); echo "rc=$?"
(printf '[%s]' ${empty:-x-y}); echo "rc=$?"
(printf '[%s]' x${empty:-x-y}y); echo "rc=$?"
(printf '[%s]' "${empty-x-y}"); echo "rc=$?"
(printf '[%s]' ${empty-x-y}); echo "rc=$?"
(printf '[%s]' x${empty-x-y}y); echo "rc=$?"
(printf '[%s]' "${empty:+x-y}"); echo "rc=$?"
(printf '[%s]' ${empty:+x-y}); echo "rc=$?"
(printf '[%s]' x${empty:+x-y}y); echo "rc=$?"
(printf '[%s]' "${empty+x-y}"); echo "rc=$?"

#### main-parameter-expansion-18
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${empty+x-y}); echo "rc=$?"
(printf '[%s]' x${empty+x-y}y); echo "rc=$?"
(printf '[%s]' "${empty:-a:b}"); echo "rc=$?"
(printf '[%s]' ${empty:-a:b}); echo "rc=$?"
(printf '[%s]' x${empty:-a:b}y); echo "rc=$?"
(printf '[%s]' "${empty-a:b}"); echo "rc=$?"
(printf '[%s]' ${empty-a:b}); echo "rc=$?"
(printf '[%s]' x${empty-a:b}y); echo "rc=$?"
(printf '[%s]' "${empty:+a:b}"); echo "rc=$?"
(printf '[%s]' ${empty:+a:b}); echo "rc=$?"
(printf '[%s]' x${empty:+a:b}y); echo "rc=$?"
(printf '[%s]' "${empty+a:b}"); echo "rc=$?"

#### main-parameter-expansion-19
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${empty+a:b}); echo "rc=$?"
(printf '[%s]' x${empty+a:b}y); echo "rc=$?"
(printf '[%s]' "${empty:-a}b}"); echo "rc=$?"
(printf '[%s]' ${empty:-a}b}); echo "rc=$?"
(printf '[%s]' x${empty:-a}b}y); echo "rc=$?"
(printf '[%s]' "${empty-a}b}"); echo "rc=$?"
(printf '[%s]' ${empty-a}b}); echo "rc=$?"
(printf '[%s]' x${empty-a}b}y); echo "rc=$?"
(printf '[%s]' "${empty:+a}b}"); echo "rc=$?"
(printf '[%s]' ${empty:+a}b}); echo "rc=$?"
(printf '[%s]' x${empty:+a}b}y); echo "rc=$?"
(printf '[%s]' "${empty+a}b}"); echo "rc=$?"

#### main-parameter-expansion-20
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${empty+a}b}); echo "rc=$?"
(printf '[%s]' x${empty+a}b}y); echo "rc=$?"
(printf '[%s]' "${empty:-*}"); echo "rc=$?"
(printf '[%s]' ${empty:-*}); echo "rc=$?"
(printf '[%s]' x${empty:-*}y); echo "rc=$?"
(printf '[%s]' "${empty-*}"); echo "rc=$?"
(printf '[%s]' ${empty-*}); echo "rc=$?"
(printf '[%s]' x${empty-*}y); echo "rc=$?"
(printf '[%s]' "${empty:+*}"); echo "rc=$?"
(printf '[%s]' ${empty:+*}); echo "rc=$?"
(printf '[%s]' x${empty:+*}y); echo "rc=$?"
(printf '[%s]' "${empty+*}"); echo "rc=$?"

#### main-parameter-expansion-21
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${empty+*}); echo "rc=$?"
(printf '[%s]' x${empty+*}y); echo "rc=$?"
(printf '[%s]' "${empty:-~}"); echo "rc=$?"
(printf '[%s]' ${empty:-~}); echo "rc=$?"
(printf '[%s]' x${empty:-~}y); echo "rc=$?"
(printf '[%s]' "${empty-~}"); echo "rc=$?"
(printf '[%s]' ${empty-~}); echo "rc=$?"
(printf '[%s]' x${empty-~}y); echo "rc=$?"
(printf '[%s]' "${empty:+~}"); echo "rc=$?"
(printf '[%s]' ${empty:+~}); echo "rc=$?"
(printf '[%s]' x${empty:+~}y); echo "rc=$?"
(printf '[%s]' "${empty+~}"); echo "rc=$?"

#### main-parameter-expansion-22
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${empty+~}); echo "rc=$?"
(printf '[%s]' x${empty+~}y); echo "rc=$?"
(printf '[%s]' "${empty:-#}"); echo "rc=$?"
(printf '[%s]' ${empty:-#}); echo "rc=$?"
(printf '[%s]' x${empty:-#}y); echo "rc=$?"
(printf '[%s]' "${empty-#}"); echo "rc=$?"
(printf '[%s]' ${empty-#}); echo "rc=$?"
(printf '[%s]' x${empty-#}y); echo "rc=$?"
(printf '[%s]' "${empty:+#}"); echo "rc=$?"
(printf '[%s]' ${empty:+#}); echo "rc=$?"
(printf '[%s]' x${empty:+#}y); echo "rc=$?"
(printf '[%s]' "${empty+#}"); echo "rc=$?"

#### main-parameter-expansion-23
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${empty+#}); echo "rc=$?"
(printf '[%s]' x${empty+#}y); echo "rc=$?"
(printf '[%s]' "${empty:--}"); echo "rc=$?"
(printf '[%s]' ${empty:--}); echo "rc=$?"
(printf '[%s]' x${empty:--}y); echo "rc=$?"
(printf '[%s]' "${empty--}"); echo "rc=$?"
(printf '[%s]' ${empty--}); echo "rc=$?"
(printf '[%s]' x${empty--}y); echo "rc=$?"
(printf '[%s]' "${empty:+-}"); echo "rc=$?"
(printf '[%s]' ${empty:+-}); echo "rc=$?"
(printf '[%s]' x${empty:+-}y); echo "rc=$?"
(printf '[%s]' "${empty+-}"); echo "rc=$?"

#### main-parameter-expansion-24
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${empty+-}); echo "rc=$?"
(printf '[%s]' x${empty+-}y); echo "rc=$?"
(printf '[%s]' "${empty:-+}"); echo "rc=$?"
(printf '[%s]' ${empty:-+}); echo "rc=$?"
(printf '[%s]' x${empty:-+}y); echo "rc=$?"
(printf '[%s]' "${empty-+}"); echo "rc=$?"
(printf '[%s]' ${empty-+}); echo "rc=$?"
(printf '[%s]' x${empty-+}y); echo "rc=$?"
(printf '[%s]' "${empty:++}"); echo "rc=$?"
(printf '[%s]' ${empty:++}); echo "rc=$?"
(printf '[%s]' x${empty:++}y); echo "rc=$?"
(printf '[%s]' "${empty++}"); echo "rc=$?"

#### main-parameter-expansion-25
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${empty++}); echo "rc=$?"
(printf '[%s]' x${empty++}y); echo "rc=$?"
(printf '[%s]' "${empty:-=}"); echo "rc=$?"
(printf '[%s]' ${empty:-=}); echo "rc=$?"
(printf '[%s]' x${empty:-=}y); echo "rc=$?"
(printf '[%s]' "${empty-=}"); echo "rc=$?"
(printf '[%s]' ${empty-=}); echo "rc=$?"
(printf '[%s]' x${empty-=}y); echo "rc=$?"
(printf '[%s]' "${empty:+=}"); echo "rc=$?"
(printf '[%s]' ${empty:+=}); echo "rc=$?"
(printf '[%s]' x${empty:+=}y); echo "rc=$?"
(printf '[%s]' "${empty+=}"); echo "rc=$?"

#### main-parameter-expansion-26
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${empty+=}); echo "rc=$?"
(printf '[%s]' x${empty+=}y); echo "rc=$?"
(printf '[%s]' "${empty:-:-}"); echo "rc=$?"
(printf '[%s]' ${empty:-:-}); echo "rc=$?"
(printf '[%s]' x${empty:-:-}y); echo "rc=$?"
(printf '[%s]' "${empty-:-}"); echo "rc=$?"
(printf '[%s]' ${empty-:-}); echo "rc=$?"
(printf '[%s]' x${empty-:-}y); echo "rc=$?"
(printf '[%s]' "${empty:+:-}"); echo "rc=$?"
(printf '[%s]' ${empty:+:-}); echo "rc=$?"
(printf '[%s]' x${empty:+:-}y); echo "rc=$?"
(printf '[%s]' "${empty+:-}"); echo "rc=$?"

#### main-parameter-expansion-27
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${empty+:-}); echo "rc=$?"
(printf '[%s]' x${empty+:-}y); echo "rc=$?"
(printf '[%s]' "${empty:-%}"); echo "rc=$?"
(printf '[%s]' ${empty:-%}); echo "rc=$?"
(printf '[%s]' x${empty:-%}y); echo "rc=$?"
(printf '[%s]' "${empty-%}"); echo "rc=$?"
(printf '[%s]' ${empty-%}); echo "rc=$?"
(printf '[%s]' x${empty-%}y); echo "rc=$?"
(printf '[%s]' "${empty:+%}"); echo "rc=$?"
(printf '[%s]' ${empty:+%}); echo "rc=$?"
(printf '[%s]' x${empty:+%}y); echo "rc=$?"
(printf '[%s]' "${empty+%}"); echo "rc=$?"

#### main-parameter-expansion-28
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${empty+%}); echo "rc=$?"
(printf '[%s]' x${empty+%}y); echo "rc=$?"
(printf '[%s]' "${#unset}"); echo "rc=$?"
(printf '[%s]' ${#unset}); echo "rc=$?"
(printf '[%s]' x${#unset}y); echo "rc=$?"
(printf '[%s]' "${unset:-d}"); echo "rc=$?"
(printf '[%s]' ${unset:-d}); echo "rc=$?"
(printf '[%s]' x${unset:-d}y); echo "rc=$?"
(printf '[%s]' "${unset-d}"); echo "rc=$?"
(printf '[%s]' ${unset-d}); echo "rc=$?"
(printf '[%s]' x${unset-d}y); echo "rc=$?"
(printf '[%s]' "${unset:+d}"); echo "rc=$?"

#### main-parameter-expansion-29
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${unset:+d}); echo "rc=$?"
(printf '[%s]' x${unset:+d}y); echo "rc=$?"
(printf '[%s]' "${unset+d}"); echo "rc=$?"
(printf '[%s]' ${unset+d}); echo "rc=$?"
(printf '[%s]' x${unset+d}y); echo "rc=$?"
(printf '[%s]' "${unset:-}"); echo "rc=$?"
(printf '[%s]' ${unset:-}); echo "rc=$?"
(printf '[%s]' x${unset:-}y); echo "rc=$?"
(printf '[%s]' "${unset-}"); echo "rc=$?"
(printf '[%s]' ${unset-}); echo "rc=$?"
(printf '[%s]' x${unset-}y); echo "rc=$?"
(printf '[%s]' "${unset:+}"); echo "rc=$?"

#### main-parameter-expansion-30
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${unset:+}); echo "rc=$?"
(printf '[%s]' x${unset:+}y); echo "rc=$?"
(printf '[%s]' "${unset+}"); echo "rc=$?"
(printf '[%s]' ${unset+}); echo "rc=$?"
(printf '[%s]' x${unset+}y); echo "rc=$?"
(printf '[%s]' "${unset:-dd ee}"); echo "rc=$?"
(printf '[%s]' "${unset-dd ee}"); echo "rc=$?"
(printf '[%s]' "${unset:+dd ee}"); echo "rc=$?"
(printf '[%s]' "${unset+dd ee}"); echo "rc=$?"
(printf '[%s]' "${unset:-x-y}"); echo "rc=$?"
(printf '[%s]' ${unset:-x-y}); echo "rc=$?"
(printf '[%s]' x${unset:-x-y}y); echo "rc=$?"

#### main-parameter-expansion-31
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${unset-x-y}"); echo "rc=$?"
(printf '[%s]' ${unset-x-y}); echo "rc=$?"
(printf '[%s]' x${unset-x-y}y); echo "rc=$?"
(printf '[%s]' "${unset:+x-y}"); echo "rc=$?"
(printf '[%s]' ${unset:+x-y}); echo "rc=$?"
(printf '[%s]' x${unset:+x-y}y); echo "rc=$?"
(printf '[%s]' "${unset+x-y}"); echo "rc=$?"
(printf '[%s]' ${unset+x-y}); echo "rc=$?"
(printf '[%s]' x${unset+x-y}y); echo "rc=$?"
(printf '[%s]' "${unset:-a:b}"); echo "rc=$?"
(printf '[%s]' ${unset:-a:b}); echo "rc=$?"
(printf '[%s]' x${unset:-a:b}y); echo "rc=$?"

#### main-parameter-expansion-32
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${unset-a:b}"); echo "rc=$?"
(printf '[%s]' ${unset-a:b}); echo "rc=$?"
(printf '[%s]' x${unset-a:b}y); echo "rc=$?"
(printf '[%s]' "${unset:+a:b}"); echo "rc=$?"
(printf '[%s]' ${unset:+a:b}); echo "rc=$?"
(printf '[%s]' x${unset:+a:b}y); echo "rc=$?"
(printf '[%s]' "${unset+a:b}"); echo "rc=$?"
(printf '[%s]' ${unset+a:b}); echo "rc=$?"
(printf '[%s]' x${unset+a:b}y); echo "rc=$?"
(printf '[%s]' "${unset:-a}b}"); echo "rc=$?"
(printf '[%s]' ${unset:-a}b}); echo "rc=$?"
(printf '[%s]' x${unset:-a}b}y); echo "rc=$?"

#### main-parameter-expansion-33
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${unset-a}b}"); echo "rc=$?"
(printf '[%s]' ${unset-a}b}); echo "rc=$?"
(printf '[%s]' x${unset-a}b}y); echo "rc=$?"
(printf '[%s]' "${unset:+a}b}"); echo "rc=$?"
(printf '[%s]' ${unset:+a}b}); echo "rc=$?"
(printf '[%s]' x${unset:+a}b}y); echo "rc=$?"
(printf '[%s]' "${unset+a}b}"); echo "rc=$?"
(printf '[%s]' ${unset+a}b}); echo "rc=$?"
(printf '[%s]' x${unset+a}b}y); echo "rc=$?"
(printf '[%s]' "${unset:-*}"); echo "rc=$?"
(printf '[%s]' ${unset:-*}); echo "rc=$?"
(printf '[%s]' x${unset:-*}y); echo "rc=$?"

#### main-parameter-expansion-34
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${unset-*}"); echo "rc=$?"
(printf '[%s]' ${unset-*}); echo "rc=$?"
(printf '[%s]' x${unset-*}y); echo "rc=$?"
(printf '[%s]' "${unset:+*}"); echo "rc=$?"
(printf '[%s]' ${unset:+*}); echo "rc=$?"
(printf '[%s]' x${unset:+*}y); echo "rc=$?"
(printf '[%s]' "${unset+*}"); echo "rc=$?"
(printf '[%s]' ${unset+*}); echo "rc=$?"
(printf '[%s]' x${unset+*}y); echo "rc=$?"
(printf '[%s]' "${unset:-~}"); echo "rc=$?"
(printf '[%s]' ${unset:-~}); echo "rc=$?"
(printf '[%s]' x${unset:-~}y); echo "rc=$?"

#### main-parameter-expansion-35
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${unset-~}"); echo "rc=$?"
(printf '[%s]' ${unset-~}); echo "rc=$?"
(printf '[%s]' x${unset-~}y); echo "rc=$?"
(printf '[%s]' "${unset:+~}"); echo "rc=$?"
(printf '[%s]' ${unset:+~}); echo "rc=$?"
(printf '[%s]' x${unset:+~}y); echo "rc=$?"
(printf '[%s]' "${unset+~}"); echo "rc=$?"
(printf '[%s]' ${unset+~}); echo "rc=$?"
(printf '[%s]' x${unset+~}y); echo "rc=$?"
(printf '[%s]' "${unset:-#}"); echo "rc=$?"
(printf '[%s]' ${unset:-#}); echo "rc=$?"
(printf '[%s]' x${unset:-#}y); echo "rc=$?"

#### main-parameter-expansion-36
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${unset-#}"); echo "rc=$?"
(printf '[%s]' ${unset-#}); echo "rc=$?"
(printf '[%s]' x${unset-#}y); echo "rc=$?"
(printf '[%s]' "${unset:+#}"); echo "rc=$?"
(printf '[%s]' ${unset:+#}); echo "rc=$?"
(printf '[%s]' x${unset:+#}y); echo "rc=$?"
(printf '[%s]' "${unset+#}"); echo "rc=$?"
(printf '[%s]' ${unset+#}); echo "rc=$?"
(printf '[%s]' x${unset+#}y); echo "rc=$?"
(printf '[%s]' "${unset:--}"); echo "rc=$?"
(printf '[%s]' ${unset:--}); echo "rc=$?"
(printf '[%s]' x${unset:--}y); echo "rc=$?"

#### main-parameter-expansion-37
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${unset--}"); echo "rc=$?"
(printf '[%s]' ${unset--}); echo "rc=$?"
(printf '[%s]' x${unset--}y); echo "rc=$?"
(printf '[%s]' "${unset:+-}"); echo "rc=$?"
(printf '[%s]' ${unset:+-}); echo "rc=$?"
(printf '[%s]' x${unset:+-}y); echo "rc=$?"
(printf '[%s]' "${unset+-}"); echo "rc=$?"
(printf '[%s]' ${unset+-}); echo "rc=$?"
(printf '[%s]' x${unset+-}y); echo "rc=$?"
(printf '[%s]' "${unset:-+}"); echo "rc=$?"
(printf '[%s]' ${unset:-+}); echo "rc=$?"
(printf '[%s]' x${unset:-+}y); echo "rc=$?"

#### main-parameter-expansion-38
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${unset-+}"); echo "rc=$?"
(printf '[%s]' ${unset-+}); echo "rc=$?"
(printf '[%s]' x${unset-+}y); echo "rc=$?"
(printf '[%s]' "${unset:++}"); echo "rc=$?"
(printf '[%s]' ${unset:++}); echo "rc=$?"
(printf '[%s]' x${unset:++}y); echo "rc=$?"
(printf '[%s]' "${unset++}"); echo "rc=$?"
(printf '[%s]' ${unset++}); echo "rc=$?"
(printf '[%s]' x${unset++}y); echo "rc=$?"
(printf '[%s]' "${unset:-=}"); echo "rc=$?"
(printf '[%s]' ${unset:-=}); echo "rc=$?"
(printf '[%s]' x${unset:-=}y); echo "rc=$?"

#### main-parameter-expansion-39
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${unset-=}"); echo "rc=$?"
(printf '[%s]' ${unset-=}); echo "rc=$?"
(printf '[%s]' x${unset-=}y); echo "rc=$?"
(printf '[%s]' "${unset:+=}"); echo "rc=$?"
(printf '[%s]' ${unset:+=}); echo "rc=$?"
(printf '[%s]' x${unset:+=}y); echo "rc=$?"
(printf '[%s]' "${unset+=}"); echo "rc=$?"
(printf '[%s]' ${unset+=}); echo "rc=$?"
(printf '[%s]' x${unset+=}y); echo "rc=$?"
(printf '[%s]' "${unset:-:-}"); echo "rc=$?"
(printf '[%s]' ${unset:-:-}); echo "rc=$?"
(printf '[%s]' x${unset:-:-}y); echo "rc=$?"

#### main-parameter-expansion-40
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${unset-:-}"); echo "rc=$?"
(printf '[%s]' ${unset-:-}); echo "rc=$?"
(printf '[%s]' x${unset-:-}y); echo "rc=$?"
(printf '[%s]' "${unset:+:-}"); echo "rc=$?"
(printf '[%s]' ${unset:+:-}); echo "rc=$?"
(printf '[%s]' x${unset:+:-}y); echo "rc=$?"
(printf '[%s]' "${unset+:-}"); echo "rc=$?"
(printf '[%s]' ${unset+:-}); echo "rc=$?"
(printf '[%s]' x${unset+:-}y); echo "rc=$?"
(printf '[%s]' "${unset:-%}"); echo "rc=$?"
(printf '[%s]' ${unset:-%}); echo "rc=$?"
(printf '[%s]' x${unset:-%}y); echo "rc=$?"

#### main-parameter-expansion-41
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${unset-%}"); echo "rc=$?"
(printf '[%s]' ${unset-%}); echo "rc=$?"
(printf '[%s]' x${unset-%}y); echo "rc=$?"
(printf '[%s]' "${unset:+%}"); echo "rc=$?"
(printf '[%s]' ${unset:+%}); echo "rc=$?"
(printf '[%s]' x${unset:+%}y); echo "rc=$?"
(printf '[%s]' "${unset+%}"); echo "rc=$?"
(printf '[%s]' ${unset+%}); echo "rc=$?"
(printf '[%s]' x${unset+%}y); echo "rc=$?"
(printf '[%s]' "${#uni}"); echo "rc=$?"
(printf '[%s]' ${#uni}); echo "rc=$?"
(printf '[%s]' x${#uni}y); echo "rc=$?"

#### main-parameter-expansion-42
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${uni:-d}"); echo "rc=$?"
(printf '[%s]' ${uni:-d}); echo "rc=$?"
(printf '[%s]' x${uni:-d}y); echo "rc=$?"
(printf '[%s]' "${uni-d}"); echo "rc=$?"
(printf '[%s]' ${uni-d}); echo "rc=$?"
(printf '[%s]' x${uni-d}y); echo "rc=$?"
(printf '[%s]' "${uni:+d}"); echo "rc=$?"
(printf '[%s]' ${uni:+d}); echo "rc=$?"
(printf '[%s]' x${uni:+d}y); echo "rc=$?"
(printf '[%s]' "${uni+d}"); echo "rc=$?"
(printf '[%s]' ${uni+d}); echo "rc=$?"
(printf '[%s]' x${uni+d}y); echo "rc=$?"

#### main-parameter-expansion-43
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${uni:-}"); echo "rc=$?"
(printf '[%s]' ${uni:-}); echo "rc=$?"
(printf '[%s]' x${uni:-}y); echo "rc=$?"
(printf '[%s]' "${uni-}"); echo "rc=$?"
(printf '[%s]' ${uni-}); echo "rc=$?"
(printf '[%s]' x${uni-}y); echo "rc=$?"
(printf '[%s]' "${uni:+}"); echo "rc=$?"
(printf '[%s]' ${uni:+}); echo "rc=$?"
(printf '[%s]' x${uni:+}y); echo "rc=$?"
(printf '[%s]' "${uni+}"); echo "rc=$?"
(printf '[%s]' ${uni+}); echo "rc=$?"
(printf '[%s]' x${uni+}y); echo "rc=$?"

#### main-parameter-expansion-44
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${uni:-dd ee}"); echo "rc=$?"
(printf '[%s]' "${uni-dd ee}"); echo "rc=$?"
(printf '[%s]' "${uni:+dd ee}"); echo "rc=$?"
(printf '[%s]' "${uni+dd ee}"); echo "rc=$?"
(printf '[%s]' "${uni:-x-y}"); echo "rc=$?"
(printf '[%s]' ${uni:-x-y}); echo "rc=$?"
(printf '[%s]' x${uni:-x-y}y); echo "rc=$?"
(printf '[%s]' "${uni-x-y}"); echo "rc=$?"
(printf '[%s]' ${uni-x-y}); echo "rc=$?"
(printf '[%s]' x${uni-x-y}y); echo "rc=$?"
(printf '[%s]' "${uni:+x-y}"); echo "rc=$?"
(printf '[%s]' ${uni:+x-y}); echo "rc=$?"

#### main-parameter-expansion-45
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${uni:+x-y}y); echo "rc=$?"
(printf '[%s]' "${uni+x-y}"); echo "rc=$?"
(printf '[%s]' ${uni+x-y}); echo "rc=$?"
(printf '[%s]' x${uni+x-y}y); echo "rc=$?"
(printf '[%s]' "${uni:-a:b}"); echo "rc=$?"
(printf '[%s]' ${uni:-a:b}); echo "rc=$?"
(printf '[%s]' x${uni:-a:b}y); echo "rc=$?"
(printf '[%s]' "${uni-a:b}"); echo "rc=$?"
(printf '[%s]' ${uni-a:b}); echo "rc=$?"
(printf '[%s]' x${uni-a:b}y); echo "rc=$?"
(printf '[%s]' "${uni:+a:b}"); echo "rc=$?"
(printf '[%s]' ${uni:+a:b}); echo "rc=$?"

#### main-parameter-expansion-46
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${uni:+a:b}y); echo "rc=$?"
(printf '[%s]' "${uni+a:b}"); echo "rc=$?"
(printf '[%s]' ${uni+a:b}); echo "rc=$?"
(printf '[%s]' x${uni+a:b}y); echo "rc=$?"
(printf '[%s]' "${uni:-a}b}"); echo "rc=$?"
(printf '[%s]' ${uni:-a}b}); echo "rc=$?"
(printf '[%s]' x${uni:-a}b}y); echo "rc=$?"
(printf '[%s]' "${uni-a}b}"); echo "rc=$?"
(printf '[%s]' ${uni-a}b}); echo "rc=$?"
(printf '[%s]' x${uni-a}b}y); echo "rc=$?"
(printf '[%s]' "${uni:+a}b}"); echo "rc=$?"
(printf '[%s]' ${uni:+a}b}); echo "rc=$?"

#### main-parameter-expansion-47
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${uni:+a}b}y); echo "rc=$?"
(printf '[%s]' "${uni+a}b}"); echo "rc=$?"
(printf '[%s]' ${uni+a}b}); echo "rc=$?"
(printf '[%s]' x${uni+a}b}y); echo "rc=$?"
(printf '[%s]' "${uni:-*}"); echo "rc=$?"
(printf '[%s]' ${uni:-*}); echo "rc=$?"
(printf '[%s]' x${uni:-*}y); echo "rc=$?"
(printf '[%s]' "${uni-*}"); echo "rc=$?"
(printf '[%s]' ${uni-*}); echo "rc=$?"
(printf '[%s]' x${uni-*}y); echo "rc=$?"
(printf '[%s]' "${uni:+*}"); echo "rc=$?"
(printf '[%s]' ${uni:+*}); echo "rc=$?"

#### main-parameter-expansion-48
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${uni:+*}y); echo "rc=$?"
(printf '[%s]' "${uni+*}"); echo "rc=$?"
(printf '[%s]' ${uni+*}); echo "rc=$?"
(printf '[%s]' x${uni+*}y); echo "rc=$?"
(printf '[%s]' "${uni:-~}"); echo "rc=$?"
(printf '[%s]' ${uni:-~}); echo "rc=$?"
(printf '[%s]' x${uni:-~}y); echo "rc=$?"
(printf '[%s]' "${uni-~}"); echo "rc=$?"
(printf '[%s]' ${uni-~}); echo "rc=$?"
(printf '[%s]' x${uni-~}y); echo "rc=$?"
(printf '[%s]' "${uni:+~}"); echo "rc=$?"
(printf '[%s]' ${uni:+~}); echo "rc=$?"

#### main-parameter-expansion-49
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${uni:+~}y); echo "rc=$?"
(printf '[%s]' "${uni+~}"); echo "rc=$?"
(printf '[%s]' ${uni+~}); echo "rc=$?"
(printf '[%s]' x${uni+~}y); echo "rc=$?"
(printf '[%s]' "${uni:-#}"); echo "rc=$?"
(printf '[%s]' ${uni:-#}); echo "rc=$?"
(printf '[%s]' x${uni:-#}y); echo "rc=$?"
(printf '[%s]' "${uni-#}"); echo "rc=$?"
(printf '[%s]' ${uni-#}); echo "rc=$?"
(printf '[%s]' x${uni-#}y); echo "rc=$?"
(printf '[%s]' "${uni:+#}"); echo "rc=$?"
(printf '[%s]' ${uni:+#}); echo "rc=$?"

#### main-parameter-expansion-50
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${uni:+#}y); echo "rc=$?"
(printf '[%s]' "${uni+#}"); echo "rc=$?"
(printf '[%s]' ${uni+#}); echo "rc=$?"
(printf '[%s]' x${uni+#}y); echo "rc=$?"
(printf '[%s]' "${uni:--}"); echo "rc=$?"
(printf '[%s]' ${uni:--}); echo "rc=$?"
(printf '[%s]' x${uni:--}y); echo "rc=$?"
(printf '[%s]' "${uni--}"); echo "rc=$?"
(printf '[%s]' ${uni--}); echo "rc=$?"
(printf '[%s]' x${uni--}y); echo "rc=$?"
(printf '[%s]' "${uni:+-}"); echo "rc=$?"
(printf '[%s]' ${uni:+-}); echo "rc=$?"

#### main-parameter-expansion-51
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${uni:+-}y); echo "rc=$?"
(printf '[%s]' "${uni+-}"); echo "rc=$?"
(printf '[%s]' ${uni+-}); echo "rc=$?"
(printf '[%s]' x${uni+-}y); echo "rc=$?"
(printf '[%s]' "${uni:-+}"); echo "rc=$?"
(printf '[%s]' ${uni:-+}); echo "rc=$?"
(printf '[%s]' x${uni:-+}y); echo "rc=$?"
(printf '[%s]' "${uni-+}"); echo "rc=$?"
(printf '[%s]' ${uni-+}); echo "rc=$?"
(printf '[%s]' x${uni-+}y); echo "rc=$?"
(printf '[%s]' "${uni:++}"); echo "rc=$?"
(printf '[%s]' ${uni:++}); echo "rc=$?"

#### main-parameter-expansion-52
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${uni:++}y); echo "rc=$?"
(printf '[%s]' "${uni++}"); echo "rc=$?"
(printf '[%s]' ${uni++}); echo "rc=$?"
(printf '[%s]' x${uni++}y); echo "rc=$?"
(printf '[%s]' "${uni:-=}"); echo "rc=$?"
(printf '[%s]' ${uni:-=}); echo "rc=$?"
(printf '[%s]' x${uni:-=}y); echo "rc=$?"
(printf '[%s]' "${uni-=}"); echo "rc=$?"
(printf '[%s]' ${uni-=}); echo "rc=$?"
(printf '[%s]' x${uni-=}y); echo "rc=$?"
(printf '[%s]' "${uni:+=}"); echo "rc=$?"
(printf '[%s]' ${uni:+=}); echo "rc=$?"

#### main-parameter-expansion-53
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${uni:+=}y); echo "rc=$?"
(printf '[%s]' "${uni+=}"); echo "rc=$?"
(printf '[%s]' ${uni+=}); echo "rc=$?"
(printf '[%s]' x${uni+=}y); echo "rc=$?"
(printf '[%s]' "${uni:-:-}"); echo "rc=$?"
(printf '[%s]' ${uni:-:-}); echo "rc=$?"
(printf '[%s]' x${uni:-:-}y); echo "rc=$?"
(printf '[%s]' "${uni-:-}"); echo "rc=$?"
(printf '[%s]' ${uni-:-}); echo "rc=$?"
(printf '[%s]' x${uni-:-}y); echo "rc=$?"
(printf '[%s]' "${uni:+:-}"); echo "rc=$?"
(printf '[%s]' ${uni:+:-}); echo "rc=$?"

#### main-parameter-expansion-54
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${uni:+:-}y); echo "rc=$?"
(printf '[%s]' "${uni+:-}"); echo "rc=$?"
(printf '[%s]' ${uni+:-}); echo "rc=$?"
(printf '[%s]' x${uni+:-}y); echo "rc=$?"
(printf '[%s]' "${uni:-%}"); echo "rc=$?"
(printf '[%s]' ${uni:-%}); echo "rc=$?"
(printf '[%s]' x${uni:-%}y); echo "rc=$?"
(printf '[%s]' "${uni-%}"); echo "rc=$?"
(printf '[%s]' ${uni-%}); echo "rc=$?"
(printf '[%s]' x${uni-%}y); echo "rc=$?"
(printf '[%s]' "${uni:+%}"); echo "rc=$?"
(printf '[%s]' ${uni:+%}); echo "rc=$?"

#### main-parameter-expansion-55
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${uni:+%}y); echo "rc=$?"
(printf '[%s]' "${uni+%}"); echo "rc=$?"
(printf '[%s]' ${uni+%}); echo "rc=$?"
(printf '[%s]' x${uni+%}y); echo "rc=$?"
(printf '[%s]' "${#sp}"); echo "rc=$?"
(printf '[%s]' "${sp:-d}"); echo "rc=$?"
(printf '[%s]' "${sp-d}"); echo "rc=$?"
(printf '[%s]' "${sp:+d}"); echo "rc=$?"
(printf '[%s]' "${sp+d}"); echo "rc=$?"
(printf '[%s]' "${sp:-}"); echo "rc=$?"
(printf '[%s]' "${sp-}"); echo "rc=$?"
(printf '[%s]' "${sp:+}"); echo "rc=$?"

#### main-parameter-expansion-56
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${sp+}"); echo "rc=$?"
(printf '[%s]' "${sp:-dd ee}"); echo "rc=$?"
(printf '[%s]' "${sp-dd ee}"); echo "rc=$?"
(printf '[%s]' "${sp:+dd ee}"); echo "rc=$?"
(printf '[%s]' "${sp+dd ee}"); echo "rc=$?"
(printf '[%s]' "${sp:-x-y}"); echo "rc=$?"
(printf '[%s]' "${sp-x-y}"); echo "rc=$?"
(printf '[%s]' "${sp:+x-y}"); echo "rc=$?"
(printf '[%s]' "${sp+x-y}"); echo "rc=$?"
(printf '[%s]' "${sp:-a:b}"); echo "rc=$?"
(printf '[%s]' "${sp-a:b}"); echo "rc=$?"
(printf '[%s]' "${sp:+a:b}"); echo "rc=$?"

#### main-parameter-expansion-57
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${sp+a:b}"); echo "rc=$?"
(printf '[%s]' "${sp:-a}b}"); echo "rc=$?"
(printf '[%s]' "${sp-a}b}"); echo "rc=$?"
(printf '[%s]' "${sp:+a}b}"); echo "rc=$?"
(printf '[%s]' "${sp+a}b}"); echo "rc=$?"
(printf '[%s]' "${sp:-*}"); echo "rc=$?"
(printf '[%s]' "${sp-*}"); echo "rc=$?"
(printf '[%s]' "${sp:+*}"); echo "rc=$?"
(printf '[%s]' "${sp+*}"); echo "rc=$?"
(printf '[%s]' "${sp:-~}"); echo "rc=$?"
(printf '[%s]' "${sp-~}"); echo "rc=$?"
(printf '[%s]' "${sp:+~}"); echo "rc=$?"

#### main-parameter-expansion-58
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${sp+~}"); echo "rc=$?"
(printf '[%s]' "${sp:-#}"); echo "rc=$?"
(printf '[%s]' "${sp-#}"); echo "rc=$?"
(printf '[%s]' "${sp:+#}"); echo "rc=$?"
(printf '[%s]' "${sp+#}"); echo "rc=$?"
(printf '[%s]' "${sp:--}"); echo "rc=$?"
(printf '[%s]' "${sp--}"); echo "rc=$?"
(printf '[%s]' "${sp:+-}"); echo "rc=$?"
(printf '[%s]' "${sp+-}"); echo "rc=$?"
(printf '[%s]' "${sp:-+}"); echo "rc=$?"
(printf '[%s]' "${sp-+}"); echo "rc=$?"
(printf '[%s]' "${sp:++}"); echo "rc=$?"

#### main-parameter-expansion-59
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${sp++}"); echo "rc=$?"
(printf '[%s]' "${sp:-=}"); echo "rc=$?"
(printf '[%s]' "${sp-=}"); echo "rc=$?"
(printf '[%s]' "${sp:+=}"); echo "rc=$?"
(printf '[%s]' "${sp+=}"); echo "rc=$?"
(printf '[%s]' "${sp:-:-}"); echo "rc=$?"
(printf '[%s]' "${sp-:-}"); echo "rc=$?"
(printf '[%s]' "${sp:+:-}"); echo "rc=$?"
(printf '[%s]' "${sp+:-}"); echo "rc=$?"
(printf '[%s]' "${sp:-%}"); echo "rc=$?"
(printf '[%s]' "${sp-%}"); echo "rc=$?"
(printf '[%s]' "${sp:+%}"); echo "rc=$?"

#### main-parameter-expansion-60
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${sp+%}"); echo "rc=$?"
(printf '[%s]' "${#star}"); echo "rc=$?"
(printf '[%s]' "${star:-d}"); echo "rc=$?"
(printf '[%s]' "${star-d}"); echo "rc=$?"
(printf '[%s]' "${star:+d}"); echo "rc=$?"
(printf '[%s]' "${star+d}"); echo "rc=$?"
(printf '[%s]' "${star:-}"); echo "rc=$?"
(printf '[%s]' "${star-}"); echo "rc=$?"
(printf '[%s]' "${star:+}"); echo "rc=$?"
(printf '[%s]' "${star+}"); echo "rc=$?"
(printf '[%s]' "${star:-dd ee}"); echo "rc=$?"
(printf '[%s]' "${star-dd ee}"); echo "rc=$?"

#### main-parameter-expansion-61
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${star:+dd ee}"); echo "rc=$?"
(printf '[%s]' "${star+dd ee}"); echo "rc=$?"
(printf '[%s]' "${star:-x-y}"); echo "rc=$?"
(printf '[%s]' "${star-x-y}"); echo "rc=$?"
(printf '[%s]' "${star:+x-y}"); echo "rc=$?"
(printf '[%s]' "${star+x-y}"); echo "rc=$?"
(printf '[%s]' "${star:-a:b}"); echo "rc=$?"
(printf '[%s]' "${star-a:b}"); echo "rc=$?"
(printf '[%s]' "${star:+a:b}"); echo "rc=$?"
(printf '[%s]' "${star+a:b}"); echo "rc=$?"
(printf '[%s]' "${star:-a}b}"); echo "rc=$?"
(printf '[%s]' "${star-a}b}"); echo "rc=$?"

#### main-parameter-expansion-62
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${star:+a}b}"); echo "rc=$?"
(printf '[%s]' "${star+a}b}"); echo "rc=$?"
(printf '[%s]' "${star:-*}"); echo "rc=$?"
(printf '[%s]' "${star-*}"); echo "rc=$?"
(printf '[%s]' "${star:+*}"); echo "rc=$?"
(printf '[%s]' "${star+*}"); echo "rc=$?"
(printf '[%s]' "${star:-~}"); echo "rc=$?"
(printf '[%s]' "${star-~}"); echo "rc=$?"
(printf '[%s]' "${star:+~}"); echo "rc=$?"
(printf '[%s]' "${star+~}"); echo "rc=$?"
(printf '[%s]' "${star:-#}"); echo "rc=$?"
(printf '[%s]' "${star-#}"); echo "rc=$?"

#### main-parameter-expansion-63
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${star:+#}"); echo "rc=$?"
(printf '[%s]' "${star+#}"); echo "rc=$?"
(printf '[%s]' "${star:--}"); echo "rc=$?"
(printf '[%s]' "${star--}"); echo "rc=$?"
(printf '[%s]' "${star:+-}"); echo "rc=$?"
(printf '[%s]' "${star+-}"); echo "rc=$?"
(printf '[%s]' "${star:-+}"); echo "rc=$?"
(printf '[%s]' "${star-+}"); echo "rc=$?"
(printf '[%s]' "${star:++}"); echo "rc=$?"
(printf '[%s]' "${star++}"); echo "rc=$?"
(printf '[%s]' "${star:-=}"); echo "rc=$?"
(printf '[%s]' "${star-=}"); echo "rc=$?"

#### main-parameter-expansion-64
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' "${star:+=}"); echo "rc=$?"
(printf '[%s]' "${star+=}"); echo "rc=$?"
(printf '[%s]' "${star:-:-}"); echo "rc=$?"
(printf '[%s]' "${star-:-}"); echo "rc=$?"
(printf '[%s]' "${star:+:-}"); echo "rc=$?"
(printf '[%s]' "${star+:-}"); echo "rc=$?"
(printf '[%s]' "${star:-%}"); echo "rc=$?"
(printf '[%s]' "${star-%}"); echo "rc=$?"
(printf '[%s]' "${star:+%}"); echo "rc=$?"
(printf '[%s]' "${star+%}"); echo "rc=$?"
(printf '[%s]' "${#?}"); echo "rc=$?"
(printf '[%s]' ${#?}); echo "rc=$?"

#### main-parameter-expansion-65
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${#?}y); echo "rc=$?"
(printf '[%s]' "${?:-d}"); echo "rc=$?"
(printf '[%s]' ${?:-d}); echo "rc=$?"
(printf '[%s]' x${?:-d}y); echo "rc=$?"
(printf '[%s]' "${?-d}"); echo "rc=$?"
(printf '[%s]' ${?-d}); echo "rc=$?"
(printf '[%s]' x${?-d}y); echo "rc=$?"
(printf '[%s]' "${?:+d}"); echo "rc=$?"
(printf '[%s]' ${?:+d}); echo "rc=$?"
(printf '[%s]' x${?:+d}y); echo "rc=$?"
(printf '[%s]' "${?+d}"); echo "rc=$?"
(printf '[%s]' ${?+d}); echo "rc=$?"

#### main-parameter-expansion-66
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${?+d}y); echo "rc=$?"
(printf '[%s]' "${?:-}"); echo "rc=$?"
(printf '[%s]' ${?:-}); echo "rc=$?"
(printf '[%s]' x${?:-}y); echo "rc=$?"
(printf '[%s]' "${?-}"); echo "rc=$?"
(printf '[%s]' ${?-}); echo "rc=$?"
(printf '[%s]' x${?-}y); echo "rc=$?"
(printf '[%s]' "${?:+}"); echo "rc=$?"
(printf '[%s]' ${?:+}); echo "rc=$?"
(printf '[%s]' x${?:+}y); echo "rc=$?"
(printf '[%s]' "${?+}"); echo "rc=$?"
(printf '[%s]' ${?+}); echo "rc=$?"

#### main-parameter-expansion-67
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${?+}y); echo "rc=$?"
(printf '[%s]' "${?:-dd ee}"); echo "rc=$?"
(printf '[%s]' "${?-dd ee}"); echo "rc=$?"
(printf '[%s]' "${?:+dd ee}"); echo "rc=$?"
(printf '[%s]' "${?+dd ee}"); echo "rc=$?"
(printf '[%s]' "${?:-x-y}"); echo "rc=$?"
(printf '[%s]' ${?:-x-y}); echo "rc=$?"
(printf '[%s]' x${?:-x-y}y); echo "rc=$?"
(printf '[%s]' "${?-x-y}"); echo "rc=$?"
(printf '[%s]' ${?-x-y}); echo "rc=$?"
(printf '[%s]' x${?-x-y}y); echo "rc=$?"
(printf '[%s]' "${?:+x-y}"); echo "rc=$?"

#### main-parameter-expansion-68
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${?:+x-y}); echo "rc=$?"
(printf '[%s]' x${?:+x-y}y); echo "rc=$?"
(printf '[%s]' "${?+x-y}"); echo "rc=$?"
(printf '[%s]' ${?+x-y}); echo "rc=$?"
(printf '[%s]' x${?+x-y}y); echo "rc=$?"
(printf '[%s]' "${?:-a:b}"); echo "rc=$?"
(printf '[%s]' ${?:-a:b}); echo "rc=$?"
(printf '[%s]' x${?:-a:b}y); echo "rc=$?"
(printf '[%s]' "${?-a:b}"); echo "rc=$?"
(printf '[%s]' ${?-a:b}); echo "rc=$?"
(printf '[%s]' x${?-a:b}y); echo "rc=$?"
(printf '[%s]' "${?:+a:b}"); echo "rc=$?"

#### main-parameter-expansion-69
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${?:+a:b}); echo "rc=$?"
(printf '[%s]' x${?:+a:b}y); echo "rc=$?"
(printf '[%s]' "${?+a:b}"); echo "rc=$?"
(printf '[%s]' ${?+a:b}); echo "rc=$?"
(printf '[%s]' x${?+a:b}y); echo "rc=$?"
(printf '[%s]' "${?:-a}b}"); echo "rc=$?"
(printf '[%s]' ${?:-a}b}); echo "rc=$?"
(printf '[%s]' x${?:-a}b}y); echo "rc=$?"
(printf '[%s]' "${?-a}b}"); echo "rc=$?"
(printf '[%s]' ${?-a}b}); echo "rc=$?"
(printf '[%s]' x${?-a}b}y); echo "rc=$?"
(printf '[%s]' "${?:+a}b}"); echo "rc=$?"

#### main-parameter-expansion-70
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${?:+a}b}); echo "rc=$?"
(printf '[%s]' x${?:+a}b}y); echo "rc=$?"
(printf '[%s]' "${?+a}b}"); echo "rc=$?"
(printf '[%s]' ${?+a}b}); echo "rc=$?"
(printf '[%s]' x${?+a}b}y); echo "rc=$?"
(printf '[%s]' "${?:-*}"); echo "rc=$?"
(printf '[%s]' ${?:-*}); echo "rc=$?"
(printf '[%s]' x${?:-*}y); echo "rc=$?"
(printf '[%s]' "${?-*}"); echo "rc=$?"
(printf '[%s]' ${?-*}); echo "rc=$?"
(printf '[%s]' x${?-*}y); echo "rc=$?"
(printf '[%s]' "${?:+*}"); echo "rc=$?"

#### main-parameter-expansion-71
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${?:+*}); echo "rc=$?"
(printf '[%s]' x${?:+*}y); echo "rc=$?"
(printf '[%s]' "${?+*}"); echo "rc=$?"
(printf '[%s]' ${?+*}); echo "rc=$?"
(printf '[%s]' x${?+*}y); echo "rc=$?"
(printf '[%s]' "${?:-~}"); echo "rc=$?"
(printf '[%s]' ${?:-~}); echo "rc=$?"
(printf '[%s]' x${?:-~}y); echo "rc=$?"
(printf '[%s]' "${?-~}"); echo "rc=$?"
(printf '[%s]' ${?-~}); echo "rc=$?"
(printf '[%s]' x${?-~}y); echo "rc=$?"
(printf '[%s]' "${?:+~}"); echo "rc=$?"

#### main-parameter-expansion-72
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${?:+~}); echo "rc=$?"
(printf '[%s]' x${?:+~}y); echo "rc=$?"
(printf '[%s]' "${?+~}"); echo "rc=$?"
(printf '[%s]' ${?+~}); echo "rc=$?"
(printf '[%s]' x${?+~}y); echo "rc=$?"
(printf '[%s]' "${?:-#}"); echo "rc=$?"
(printf '[%s]' ${?:-#}); echo "rc=$?"
(printf '[%s]' x${?:-#}y); echo "rc=$?"
(printf '[%s]' "${?-#}"); echo "rc=$?"
(printf '[%s]' ${?-#}); echo "rc=$?"
(printf '[%s]' x${?-#}y); echo "rc=$?"
(printf '[%s]' "${?:+#}"); echo "rc=$?"

#### main-parameter-expansion-73
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${?:+#}); echo "rc=$?"
(printf '[%s]' x${?:+#}y); echo "rc=$?"
(printf '[%s]' "${?+#}"); echo "rc=$?"
(printf '[%s]' ${?+#}); echo "rc=$?"
(printf '[%s]' x${?+#}y); echo "rc=$?"
(printf '[%s]' "${?:--}"); echo "rc=$?"
(printf '[%s]' ${?:--}); echo "rc=$?"
(printf '[%s]' x${?:--}y); echo "rc=$?"
(printf '[%s]' "${?--}"); echo "rc=$?"
(printf '[%s]' ${?--}); echo "rc=$?"
(printf '[%s]' x${?--}y); echo "rc=$?"
(printf '[%s]' "${?:+-}"); echo "rc=$?"

#### main-parameter-expansion-74
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${?:+-}); echo "rc=$?"
(printf '[%s]' x${?:+-}y); echo "rc=$?"
(printf '[%s]' "${?+-}"); echo "rc=$?"
(printf '[%s]' ${?+-}); echo "rc=$?"
(printf '[%s]' x${?+-}y); echo "rc=$?"
(printf '[%s]' "${?:-+}"); echo "rc=$?"
(printf '[%s]' ${?:-+}); echo "rc=$?"
(printf '[%s]' x${?:-+}y); echo "rc=$?"
(printf '[%s]' "${?-+}"); echo "rc=$?"
(printf '[%s]' ${?-+}); echo "rc=$?"
(printf '[%s]' x${?-+}y); echo "rc=$?"
(printf '[%s]' "${?:++}"); echo "rc=$?"

#### main-parameter-expansion-75
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${?:++}); echo "rc=$?"
(printf '[%s]' x${?:++}y); echo "rc=$?"
(printf '[%s]' "${?++}"); echo "rc=$?"
(printf '[%s]' ${?++}); echo "rc=$?"
(printf '[%s]' x${?++}y); echo "rc=$?"
(printf '[%s]' "${?:-=}"); echo "rc=$?"
(printf '[%s]' ${?:-=}); echo "rc=$?"
(printf '[%s]' x${?:-=}y); echo "rc=$?"
(printf '[%s]' "${?-=}"); echo "rc=$?"
(printf '[%s]' ${?-=}); echo "rc=$?"
(printf '[%s]' x${?-=}y); echo "rc=$?"
(printf '[%s]' "${?:+=}"); echo "rc=$?"

#### main-parameter-expansion-76
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${?:+=}); echo "rc=$?"
(printf '[%s]' x${?:+=}y); echo "rc=$?"
(printf '[%s]' "${?+=}"); echo "rc=$?"
(printf '[%s]' ${?+=}); echo "rc=$?"
(printf '[%s]' x${?+=}y); echo "rc=$?"
(printf '[%s]' "${?:-:-}"); echo "rc=$?"
(printf '[%s]' ${?:-:-}); echo "rc=$?"
(printf '[%s]' x${?:-:-}y); echo "rc=$?"
(printf '[%s]' "${?-:-}"); echo "rc=$?"
(printf '[%s]' ${?-:-}); echo "rc=$?"
(printf '[%s]' x${?-:-}y); echo "rc=$?"
(printf '[%s]' "${?:+:-}"); echo "rc=$?"

#### main-parameter-expansion-77
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${?:+:-}); echo "rc=$?"
(printf '[%s]' x${?:+:-}y); echo "rc=$?"
(printf '[%s]' "${?+:-}"); echo "rc=$?"
(printf '[%s]' ${?+:-}); echo "rc=$?"
(printf '[%s]' x${?+:-}y); echo "rc=$?"
(printf '[%s]' "${?:-%}"); echo "rc=$?"
(printf '[%s]' ${?:-%}); echo "rc=$?"
(printf '[%s]' x${?:-%}y); echo "rc=$?"
(printf '[%s]' "${?-%}"); echo "rc=$?"
(printf '[%s]' ${?-%}); echo "rc=$?"
(printf '[%s]' x${?-%}y); echo "rc=$?"
(printf '[%s]' "${?:+%}"); echo "rc=$?"

#### main-parameter-expansion-78
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${?:+%}); echo "rc=$?"
(printf '[%s]' x${?:+%}y); echo "rc=$?"
(printf '[%s]' "${?+%}"); echo "rc=$?"
(printf '[%s]' ${?+%}); echo "rc=$?"
(printf '[%s]' x${?+%}y); echo "rc=$?"
(printf '[%s]' "${set:-}"); echo "rc=$?"
(printf '[%s]' ${set:-}); echo "rc=$?"
(printf '[%s]' x${set:-}y); echo "rc=$?"
(printf '[%s]' "${set-}"); echo "rc=$?"
(printf '[%s]' ${set-}); echo "rc=$?"
(printf '[%s]' x${set-}y); echo "rc=$?"
(printf '[%s]' "${empty:-}"); echo "rc=$?"

#### main-parameter-expansion-79
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${empty:-}); echo "rc=$?"
(printf '[%s]' x${empty:-}y); echo "rc=$?"
(printf '[%s]' "${unset:-}"); echo "rc=$?"
(printf '[%s]' ${unset:-}); echo "rc=$?"
(printf '[%s]' x${unset:-}y); echo "rc=$?"
(printf '[%s]' "${unset:+}"); echo "rc=$?"
(printf '[%s]' ${unset:+}); echo "rc=$?"
(printf '[%s]' x${unset:+}y); echo "rc=$?"
(printf '[%s]' "${set:+}"); echo "rc=$?"
(printf '[%s]' ${set:+}); echo "rc=$?"
(printf '[%s]' x${set:+}y); echo "rc=$?"
(printf '[%s]' "${#}"); echo "rc=$?"

#### main-parameter-expansion-80
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${#}); echo "rc=$?"
(printf '[%s]' x${#}y); echo "rc=$?"
(printf '[%s]' "${#unset}"); echo "rc=$?"
(printf '[%s]' ${#unset}); echo "rc=$?"
(printf '[%s]' x${#unset}y); echo "rc=$?"
(printf '[%s]' "${set:-$empty}"); echo "rc=$?"
(printf '[%s]' ${set:-$empty}); echo "rc=$?"
(printf '[%s]' x${set:-$empty}y); echo "rc=$?"
(printf '[%s]' "${unset:-$set}"); echo "rc=$?"
(printf '[%s]' ${unset:-$set}); echo "rc=$?"
(printf '[%s]' x${unset:-$set}y); echo "rc=$?"
(printf '[%s]' "${unset:-${set}}"); echo "rc=$?"

#### main-parameter-expansion-81
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' ${unset:-${set}}); echo "rc=$?"
(printf '[%s]' x${unset:-${set}}y); echo "rc=$?"
(printf '[%s]' "${unset:-`echo x`}"); echo "rc=$?"
(printf '[%s]' "${unset:-$(echo x)}"); echo "rc=$?"
(printf '[%s]' "${unset:=x}"); echo "rc=$?"
(printf '[%s]' ${unset:=x}); echo "rc=$?"
(printf '[%s]' x${unset:=x}y); echo "rc=$?"
(printf '[%s]' "${unset:?}"); echo "rc=$?"
(printf '[%s]' ${unset:?}); echo "rc=$?"
(printf '[%s]' x${unset:?}y); echo "rc=$?"
(printf '[%s]' "${set%l*}"); echo "rc=$?"
(printf '[%s]' ${set%l*}); echo "rc=$?"

#### main-parameter-expansion-82
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${set%l*}y); echo "rc=$?"
(printf '[%s]' "${set#h}"); echo "rc=$?"
(printf '[%s]' ${set#h}); echo "rc=$?"
(printf '[%s]' x${set#h}y); echo "rc=$?"
(printf '[%s]' "${set/l/L}"); echo "rc=$?"
(printf '[%s]' ${set/l/L}); echo "rc=$?"
(printf '[%s]' x${set/l/L}y); echo "rc=$?"
(printf '[%s]' "${set:1}"); echo "rc=$?"
(printf '[%s]' ${set:1}); echo "rc=$?"
(printf '[%s]' x${set:1}y); echo "rc=$?"
(printf '[%s]' "${set:1:2}"); echo "rc=$?"
(printf '[%s]' ${set:1:2}); echo "rc=$?"

#### main-parameter-expansion-83
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${set:1:2}y); echo "rc=$?"
(printf '[%s]' "${set^^}"); echo "rc=$?"
(printf '[%s]' ${set^^}); echo "rc=$?"
(printf '[%s]' x${set^^}y); echo "rc=$?"
(printf '[%s]' "${1:-d}"); echo "rc=$?"
(printf '[%s]' ${1:-d}); echo "rc=$?"
(printf '[%s]' x${1:-d}y); echo "rc=$?"
(printf '[%s]' "${1}"); echo "rc=$?"
(printf '[%s]' ${1}); echo "rc=$?"
(printf '[%s]' x${1}y); echo "rc=$?"
(printf '[%s]' "${HOME:-h}"); echo "rc=$?"
(printf '[%s]' ${HOME:-h}); echo "rc=$?"

#### main-parameter-expansion-84
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${HOME:-h}y); echo "rc=$?"
(printf '[%s]' "${-}"); echo "rc=$?"
(printf '[%s]' ${-}); echo "rc=$?"
(printf '[%s]' x${-}y); echo "rc=$?"
(printf '[%s]' "${@:-d}"); echo "rc=$?"
(printf '[%s]' ${@:-d}); echo "rc=$?"
(printf '[%s]' x${@:-d}y); echo "rc=$?"
(printf '[%s]' "${*:-d}"); echo "rc=$?"
(printf '[%s]' ${*:-d}); echo "rc=$?"
(printf '[%s]' x${*:-d}y); echo "rc=$?"
(printf '[%s]' "${set::-d}"); echo "rc=$?"
(printf '[%s]' ${set::-d}); echo "rc=$?"

#### main-parameter-expansion-85
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${set::-d}y); echo "rc=$?"
(printf '[%s]' "${set:--d}"); echo "rc=$?"
(printf '[%s]' ${set:--d}); echo "rc=$?"
(printf '[%s]' x${set:--d}y); echo "rc=$?"
(printf '[%s]' "${set:-d}}"); echo "rc=$?"
(printf '[%s]' ${set:-d}}); echo "rc=$?"
(printf '[%s]' x${set:-d}}y); echo "rc=$?"
(printf '[%s]' "${set:-\}}"); echo "rc=$?"
(printf '[%s]' ${set:-\}}); echo "rc=$?"
(printf '[%s]' x${set:-\}}y); echo "rc=$?"
(printf '[%s]' "${set:-"q"}"); echo "rc=$?"
(printf '[%s]' ${set:-"q"}); echo "rc=$?"

#### main-parameter-expansion-86
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(printf '[%s]' x${set:-"q"}y); echo "rc=$?"
(printf '[%s]' "${unset:-'q'}"); echo "rc=$?"
(printf '[%s]' ${unset:-'q'}); echo "rc=$?"
(printf '[%s]' x${unset:-'q'}y); echo "rc=$?"
(printf '[%s]' "${unset:-\ }"); echo "rc=$?"
(echo ${#set} ${unset:-fallback} ${empty:-empty_fb} ${empty-set_empty} ${set:+present} ${unset:+nope}); echo "rc=$?"
(FOO=hello; EMPTY=''; echo ${#FOO} ${UNSET:-fallback} ${EMPTY:-empty_fb} ${EMPTY-set_empty} ${FOO:+present} ${UNSET:+nope}); echo "rc=$?"
(FOO=a; printf '[%s]' ${FOO:-b} ${BAR:-c}); echo "rc=$?"
(X=${unset:-assigned}; printf '[%s]' "$X"); echo "rc=$?"
(printf '[%s]' ${unset:-a}${unset:-b}); echo "rc=$?"
(printf '[%s]' ${#set}${#empty}); echo "rc=$?"
(echo ${unset:-out} > ${unset:-redir}); echo "rc=$?"

#### main-parameter-expansion-87
HOME=/nonexistent; export LC_ALL=C.UTF-8
set='hello'
empty=''
uni='été日'
sp='a b'
star='*'
(echo ${unset:-hi} | cat); echo "rc=$?"
(false; echo ${?} ${#?} ${?:-d}); echo "rc=$?"
(true && echo ${unset:-and} || echo no); echo "rc=$?"
(printf '[%s]' "${unset:-a   b}"); echo "rc=$?"
(printf '[%s]' "${sp:+x y}"); echo "rc=$?"
(printf '[%s]' ${unset:-$HOME}); echo "rc=$?"

#### main-pipe-both-1
HOME=/nonexistent; export LC_ALL=C.UTF-8
(sh -c 'echo out; echo err >&2' |& cat); echo "rc=$?"
(sh -c 'echo out; echo err >&2' | cat); echo "rc=$?"
(sh -c 'echo out; echo err >&2' |& sh -c 'grep err'); echo "rc=$?"
(sh -c 'echo out; echo err >&2' |& sh -c 'grep -c .'); echo "rc=$?"
(sh -c 'echo err >&2' |& cat); echo "rc=$?"
(sh -c 'echo err >&2' |& cat |& cat); echo "rc=$?"
(sh -c 'echo a; echo b >&2' |& sh -c 'echo first; cat; echo last >&2' |& cat); echo "rc=$?"
(sh -c 'echo a; echo b >&2' | sh -c 'echo first; cat; echo last >&2' |& cat); echo "rc=$?"
(sh -c 'echo a; echo b >&2' |& sh -c 'cat >&2' 2>/dev/null); echo "rc=$?"
(sh -c 'echo err >&2' 2>/dev/null |& cat); echo "rc=$?"
(sh -c 'echo err >&2' 2>&1 |& cat); echo "rc=$?"
(sh -c 'echo out; echo err >&2' >/dev/null |& cat); echo "rc=$?"

#### main-pipe-both-2
HOME=/nonexistent; export LC_ALL=C.UTF-8
(sh -c 'echo out; echo err >&2' |&cat); echo "rc=$?"
(sh -c 'echo out; echo err >&2'|&cat); echo "rc=$?"
(sh -c 'echo out; echo err >&2' |&
cat); echo "rc=$?"
(sh -c 'exit 3' |& cat; echo $?); echo "rc=$?"
(sh -c 'echo x >&2; exit 3' |& cat; echo $?); echo "rc=$?"
(sh -c 'echo x >&2' |& sh -c 'cat >&2' 2>&1 |& sh -c 'cat'); echo "rc=$?"
(echo x |& cat); echo "rc=$?"
(echo 'a|&b'); echo "rc=$?"
(echo "a |& b"); echo "rc=$?"
(echo a|&cat); echo "rc=$?"
(sh -c 'echo err >&2' |& cat && echo ok); echo "rc=$?"
(sh -c 'echo err >&2' |& cat; sh -c 'echo err2 >&2' |& cat); echo "rc=$?"

#### main-control-flow-1
HOME=/nonexistent; export LC_ALL=C.UTF-8
mkdir sub
printf 'alpha\nbeta\ngamma\n' > a.txt
printf 'one two three\nfour five\n' > b.txt
: > empty.txt
ln -s a.txt link.txt
cat > lib.sh <<'LIB'
LIB_VAR=loaded
greet() {
  local who=$1
  echo "hi $who from $LIB_VAR"
}
if [ "$1" = "early" ]; then
  return 7
fi
LIB
(if false; then echo yes; fi); echo "rc=$?"
(if false; then echo a; elif true; then echo b; else echo c; fi); echo "rc=$?"
(if false; then echo a; elif false; then echo b; else echo c; fi); echo "rc=$?"
(if true; then if false; then echo inner1; else echo inner2; fi; fi); echo "rc=$?"
(set -e; if false; then echo no; else echo ok; fi; echo after); echo "rc=$?"
(for x in a b c; do echo $x; done); echo "rc=$?"
(for x in; do echo $x; done); echo "rc=$?"
(list='one two three'; for x in $list; do echo "[$x]"; done); echo "rc=$?"
(for x in 'a b' c; do echo "[$x]"; done); echo "rc=$?"
(for x in 1 2 3 4 5; do if [ $x -eq 2 ]; then continue; fi; if [ $x -eq 4 ]; then break; fi; echo $x; done); echo "rc=$?"
(for i in 1 2; do for j in a b c; do if [ $j = b ]; then break 2; fi; echo $i$j; done; done); echo "rc=$?"
(for i in 1 2; do for j in a b; do if [ $j = a ]; then continue 2; fi; echo $i$j; done; echo after-$i; done); echo "rc=$?"

#### main-control-flow-2
HOME=/nonexistent; export LC_ALL=C.UTF-8
mkdir sub
printf 'alpha\nbeta\ngamma\n' > a.txt
printf 'one two three\nfour five\n' > b.txt
: > empty.txt
ln -s a.txt link.txt
cat > lib.sh <<'LIB'
LIB_VAR=loaded
greet() {
  local who=$1
  echo "hi $who from $LIB_VAR"
}
if [ "$1" = "early" ]; then
  return 7
fi
LIB
(i=0; while [ $i -lt 5 ]; do echo $i; i=$((i + 1)); done); echo "rc=$?"
(i=0; until [ $i -ge 3 ]; do echo $i; i=$((i + 1)); done); echo "rc=$?"
(while false; do echo never; done); echo "rc=$?"
(until true; do echo never; done); echo "rc=$?"
({ echo one; echo two; }); echo "rc=$?"
({ echo a; echo b; echo c; } | head -n 2); echo "rc=$?"
(for x in a b c; do echo $x; done | awk '/b/'); echo "rc=$?"
(printf 'x\ny\nz\n' | while read line; do echo "got:$line"; done); echo "rc=$?"
(while read -r a b; do echo "[$a][$b]"; done < b.txt); echo "rc=$?"
(printf 'a\nb\nc\n' | { read first; echo "1:$first"; cat; }); echo "rc=$?"
(printf 'no_nl' | { read x; echo "rc=$? x=$x"; }); echo "rc=$?"
(test -f a.txt && echo file); echo "rc=$?"

#### main-control-flow-3
HOME=/nonexistent; export LC_ALL=C.UTF-8
mkdir sub
printf 'alpha\nbeta\ngamma\n' > a.txt
printf 'one two three\nfour five\n' > b.txt
: > empty.txt
ln -s a.txt link.txt
cat > lib.sh <<'LIB'
LIB_VAR=loaded
greet() {
  local who=$1
  echo "hi $who from $LIB_VAR"
}
if [ "$1" = "early" ]; then
  return 7
fi
LIB
(test -d sub && echo dir); echo "rc=$?"
(test -L link.txt && echo link); echo "rc=$?"
(test -s a.txt && ! test -s empty.txt && echo size); echo "rc=$?"
(test -z '' && test -n hi && echo str); echo "rc=$?"
([ 5 -eq 5 ] && [ 3 -lt 5 ] && [ 5 -ge 5 ] && [ 4 -ne 5 ] && echo int); echo "rc=$?"
([ a = a -a b != c ] && echo compound); echo "rc=$?"
([ ! -e nonexistent ] && echo neg); echo "rc=$?"
([[ -f a.txt && -d sub ]] && echo db1); echo "rc=$?"
([[ foo == f* && foo != 'f*' ]] && echo glob); echo "rc=$?"
([[ 'a/b/c' == a*c ]] && echo globslash); echo "rc=$?"
([[ abc < def && xyz > abc ]] && echo lex); echo "rc=$?"
([[ hello123 =~ ^[a-z]+[0-9]+$ ]] && echo regex); echo "rc=$?"

#### main-control-flow-4
HOME=/nonexistent; export LC_ALL=C.UTF-8
mkdir sub
printf 'alpha\nbeta\ngamma\n' > a.txt
printf 'one two three\nfour five\n' > b.txt
: > empty.txt
ln -s a.txt link.txt
cat > lib.sh <<'LIB'
LIB_VAR=loaded
greet() {
  local who=$1
  echo "hi $who from $LIB_VAR"
}
if [ "$1" = "early" ]; then
  return 7
fi
LIB
(x=5; [[ x -eq 5 && x -lt 10 ]] && echo arithcmp); echo "rc=$?"
(y=1; [[ -v y && ! -v nope ]] && echo varset); echo "rc=$?"
([[ false_branch == nope || true_branch == true* ]] && echo orok); echo "rc=$?"
(f() { echo "n=$# 1=$1 2=$2"; }; f alpha beta); echo "rc=$?"
(function g { echo "all=$*"; }; g one two three); echo "rc=$?"
(h() { for a in "$@"; do echo "[$a]"; done; }; h 'a b' c ''); echo "rc=$?"
(h() { for a; do echo "[$a]"; done; }; h 'x y' z); echo "rc=$?"
(x=outer; f() { local x=inner; echo $x; }; f; echo $x); echo "rc=$?"
(f() { local tmp=42; echo $tmp; }; f; echo "after:${tmp:-unset}"); echo "rc=$?"
(f() { if [ $1 -gt 0 ]; then return 42; fi; echo fell; }; f 1; echo rc=$?); echo "rc=$?"
(f() { echo $1; shift; echo $1 $#; shift 2; echo $#; }; f a b c d); echo "rc=$?"
(f() { echo "hi $1"; }; type -t f); echo "rc=$?"

#### main-control-flow-5
HOME=/nonexistent; export LC_ALL=C.UTF-8
mkdir sub
printf 'alpha\nbeta\ngamma\n' > a.txt
printf 'one two three\nfour five\n' > b.txt
: > empty.txt
ln -s a.txt link.txt
cat > lib.sh <<'LIB'
LIB_VAR=loaded
greet() {
  local who=$1
  echo "hi $who from $LIB_VAR"
}
if [ "$1" = "early" ]; then
  return 7
fi
LIB
(f() { echo hi; }; unset -f f; type -t f); echo "rc=$?"
(fact() { if [ $1 -le 1 ]; then echo 1; return 0; fi; local prev=$(fact $(($1 - 1))); echo $(($1 * prev)); }; fact 6); echo "rc=$?"
(source ./lib.sh; greet world); echo "rc=$?"
(. ./lib.sh early; echo rc=$?); echo "rc=$?"
(source ./lib.sh && echo $LIB_VAR); echo "rc=$?"
(i=0; s=0; while [[ $i -lt 50 ]]; do i=$((i + 1)); s=$((s + i)); done; echo $s); echo "rc=$?"

#### main-arith-1
HOME=/nonexistent; export LC_ALL=C.UTF-8
(echo $((1 + 2))); echo "rc=$?"
(echo $((10 - 3 * 4))); echo "rc=$?"
(echo $(((10 - 3) * 4))); echo "rc=$?"
(echo $((2 ** 10))); echo "rc=$?"
(echo $((17 / 5)) $((17 % 5))); echo "rc=$?"
(echo $((-7 + 3)) $((+5)) $((!0)) $((!5)) $((~0))); echo "rc=$?"
(echo $((0xff)) $((077)) $((2#101010)) $((16#2a))); echo "rc=$?"
(echo $((1 << 4)) $((32 >> 2)) $((5 & 3)) $((5 | 2)) $((5 ^ 3))); echo "rc=$?"
(echo $((3 < 5)) $((5 <= 5)) $((5 > 3)) $((5 >= 6)) $((4 == 4)) $((4 != 4))); echo "rc=$?"
(echo $((1 && 2)) $((1 && 0)) $((0 || 5)) $((0 || 0))); echo "rc=$?"
(echo $((1 ? 10 : 20)) $((0 ? 10 : 20))); echo "rc=$?"
(echo $((1, 2, 3 + 4))); echo "rc=$?"

#### main-arith-2
HOME=/nonexistent; export LC_ALL=C.UTF-8
(x=5; echo $((x + 3)) $(($x * 2))); echo "rc=$?"
(x=10; echo $((x += 5)) $x); echo "rc=$?"
(x=10; echo $((++x)) $((x++)) $x); echo "rc=$?"
(x=10; echo $((--x)) $((x--)) $x); echo "rc=$?"
(x=0; echo $((0 && (x = 99))) $x); echo "rc=$?"
(x=0; echo $((1 || (x = 99))) $x); echo "rc=$?"
(x=0; echo $((1 ? 7 : (x = 99))) $x); echo "rc=$?"
(echo $((unset_var + 42))); echo "rc=$?"
(echo $(( ))); echo "rc=$?"
(echo $(( $(echo 20) + 22 ))); echo "rc=$?"
(echo $(( $((2 + 3)) * $((4 + 5)) ))); echo "rc=$?"
(echo $(( ${unset:-10} * 3 ))); echo "rc=$?"

#### main-arith-3
HOME=/nonexistent; export LC_ALL=C.UTF-8
(echo $((1 / 0))); echo "rc=$?"
(echo $((1 % 0))); echo "rc=$?"
(echo $((64#@)) $((64#_)) $((64#a)) $((64#A))); echo "rc=$?"

#### main-command-substitution-1
HOME=/nonexistent; export LC_ALL=C.UTF-8
printf '1.2.3\n' > ver.txt
(echo $(echo hello)); echo "rc=$?"
(echo "$(echo hello)"); echo "rc=$?"
(printf '[%s]' $(printf 'a  b\nc\n\n')); echo "rc=$?"
(printf '[%s]' "$(printf 'a  b\nc\n\n')"); echo "rc=$?"
(printf '[%s]' x$(printf 'a b')y); echo "rc=$?"
(printf '[%s]' $(printf '')); echo "rc=$?"
(printf '[%s]' "$(printf '')"); echo "rc=$?"
(printf '[%s]' $(printf '   ')); echo "rc=$?"
(echo $(echo $(echo nested))); echo "rc=$?"
(echo $(echo 'a)b')); echo "rc=$?"
(echo $(echo "a)b")); echo "rc=$?"
(echo $(echo a\)b)); echo "rc=$?"

#### main-command-substitution-2
HOME=/nonexistent; export LC_ALL=C.UTF-8
printf '1.2.3\n' > ver.txt
(x=$(echo hi); echo $x); echo "rc=$?"
(x=$(false); echo $?); echo "rc=$?"
(x=$(true); echo $?); echo "rc=$?"
(cd $(echo /tmp); echo $PWD); echo "rc=$?"
(x=outer; echo $(x=inner; echo $x) $x); echo "rc=$?"
(echo $((echo sub1); echo sub2)); echo "rc=$?"

#### main-compound-in-pipeline-position-1
HOME=/nonexistent; export LC_ALL=C.UTF-8
printf x > tiny; printf 'xxxxxxxxxx' > mid; head -c 100 /dev/zero | tr '\0' x > big; printf 'line one\nline two\n' > f2
([[ -z "" ]] && echo empty); echo "rc=$?"
([[ -z "x" ]] || echo nonempty); echo "rc=$?"
(true && [[ a == a ]] && echo z); echo "rc=$?"
(false || [[ a == a ]] && echo y); echo "rc=$?"
(echo go; [[ a == a ]] && echo semi); echo "rc=$?"
(! false && echo negated); echo "rc=$?"
(false || ! false && echo negated-or); echo "rc=$?"
(true && ! true || echo negated-and); echo "rc=$?"
(((1 + 2 == 3)) && echo arith); echo "rc=$?"
(true && ((0)) || echo zero); echo "rc=$?"
(echo a | while read -r l; do echo got $l; done); echo "rc=$?"
(printf 'a\nb\n' | while read -r l; do echo got $l; done); echo "rc=$?"

#### main-compound-in-pipeline-position-2
HOME=/nonexistent; export LC_ALL=C.UTF-8
printf x > tiny; printf 'xxxxxxxxxx' > mid; head -c 100 /dev/zero | tr '\0' x > big; printf 'line one\nline two\n' > f2
(echo a && while false; do :; done; echo end); echo "rc=$?"
(false || if true; then echo yes; fi); echo "rc=$?"
(true && for i in 1 2; do echo $i; done); echo "rc=$?"
(true && until true; do :; done; echo until); echo "rc=$?"
(true && case b in b) echo matched;; esac); echo "rc=$?"
(echo b | case b in b) echo piped-case;; esac); echo "rc=$?"
(true && { echo one; echo two; }); echo "rc=$?"
(echo x | { read v; echo got $v; }); echo "rc=$?"
(true && function f { echo in-f; }; f); echo "rc=$?"
(echo a | cat | while read -r l; do echo $l; done); echo "rc=$?"
(true && eval 'echo ev'); echo "rc=$?"
(true && source /dev/null; echo sourced); echo "rc=$?"

#### main-compound-in-pipeline-position-3
HOME=/nonexistent; export LC_ALL=C.UTF-8
printf x > tiny; printf 'xxxxxxxxxx' > mid; head -c 100 /dev/zero | tr '\0' x > big; printf 'line one\nline two\n' > f2
(echo a | . /dev/null; echo dotted); echo "rc=$?"
(echo x >&2); echo "rc=$?"
(echo x 1>&2); echo "rc=$?"
(echo x >&2 2>&1); echo "rc=$?"
(echo x 2>&1 >&2); echo "rc=$?"
(echo x 1>&2 | cat); echo "rc=$?"
(echo a >&2 && echo b >&2); echo "rc=$?"
(echo x 1>f); echo "rc=$?"
(echo x 1>>f; echo y 1>>f); echo "rc=$?"
(echo x 3>f); echo "rc=$?"
(echo x 10>f); echo "rc=$?"
(cat 0<f2; echo done); echo "rc=$?"

#### main-compound-in-pipeline-position-4
HOME=/nonexistent; export LC_ALL=C.UTF-8
printf x > tiny; printf 'xxxxxxxxxx' > mid; head -c 100 /dev/zero | tr '\0' x > big; printf 'line one\nline two\n' > f2
(cat <&0; echo dup-in); echo "rc=$?"
(cat 0<&0; echo dup-in-n); echo "rc=$?"
(echo x &>>f; echo y &>>f); echo "rc=$?"
(echo x >|f); echo "rc=$?"
(echo x 2>|f); echo "rc=$?"
(echo hi |& cat); echo "rc=$?"
(echo hi 2>&1 | cat); echo "rc=$?"
(echo hi >f 2>&1); echo "rc=$?"
(echo a1>f); echo "rc=$?"
(echo 1 2 3 > f); echo "rc=$?"
(while read -r l; do echo $l >&2; done < f2); echo "rc=$?"
(echo hi 2>&1); echo "rc=$?"

#### main-compound-in-pipeline-position-5
HOME=/nonexistent; export LC_ALL=C.UTF-8
printf x > tiny; printf 'xxxxxxxxxx' > mid; head -c 100 /dev/zero | tr '\0' x > big; printf 'line one\nline two\n' > f2
(/usr/bin/echo hi 2>f); echo "rc=$?"
(/usr/bin/echo hi &>f); echo "rc=$?"
(echo hi > f); echo "rc=$?"
(echo a1 > f); echo "rc=$?"
(echo 1 > f); echo "rc=$?"
(echo a | tr a b | tr b c); echo "rc=$?"
(true && echo native); echo "rc=$?"
(echo err 2>&1 | cat); echo "rc=$?"
