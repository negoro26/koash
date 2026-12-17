#### alias define and use
## stdin
alias ll='echo LL'
ll a b

#### alias several at once
## stdin
alias a='echo A' b='echo B'
a
b

#### alias listing is sorted and quoted
## stdin
alias zz=1 b='it'\''s' c="x y"
alias
alias -p

#### alias show one
## stdin
alias q='echo Q'
alias q

#### alias show missing
## stdin
alias nope
echo $?
alias nope

#### alias unalias one
## stdin
alias q='echo Q'
q
unalias q
q

#### alias unalias all
## stdin
alias a=1 b=2
unalias -a
alias
echo done

#### alias unalias missing
## stdin
unalias nope
echo $?

#### alias unalias usage
## stdin
unalias
echo $?

#### alias invalid names
## stdin
alias a/b=c
echo $?
alias 'a b'=c
echo $?
alias 'a$b'=c
echo $?
alias

#### alias equals in value
## stdin
alias a=b=c
alias a

#### alias dash name
## stdin
alias -- -n=x
alias

#### alias redefine
## stdin
alias q='echo 1'
q
alias q='echo 2'
q

#### alias empty value
## stdin
alias x=''
x echo hi

#### alias trailing blank expands next word
## stdin
alias sudo='echo SUDO '
alias ll='echo LL'
sudo ll x

#### alias trailing blank chains
## stdin
alias e='echo '
e e e hi

#### alias no blank no chaining
## stdin
alias w='echo'
alias ll='echo LL'
w ll

#### alias self reference
## stdin
alias echo='echo X'
echo hi

#### alias mutual reference
## stdin
alias a=b b=a
a

#### alias after pipe
## stdin
alias p='echo P'
echo x | p

#### alias after and or semi
## stdin
alias p='echo P'
false || p && p ; p

#### alias alias value with pipe
## stdin
alias lp='echo hi |'
lp cat

#### alias alias value with and
## stdin
alias both='echo 1 && echo 2'
both

#### alias quoted word
## stdin
alias p='echo P'
"p"
'p'
\p
p

#### alias not an argument
## stdin
alias p='echo P'
echo p

#### alias assignment prefix
## stdin
alias p='echo P'
X=1 p

#### alias redirect before command
## stdin
alias p='echo P'
>/dev/null p
p

#### alias defined on the same line
## stdin
alias q='echo Q'; q

#### alias defined on the next line
## stdin
alias q='echo Q'
q

#### alias unalias then use
## stdin
alias q='echo Q'
unalias q
q

#### alias inside if
## stdin
alias q='echo Q'
if true; then q; fi

#### alias with command substitution
## stdin
alias q='echo Q'
q $(echo sub)

#### alias alias is not exported
## stdin
alias q='echo Q'
sh -c 'q'
