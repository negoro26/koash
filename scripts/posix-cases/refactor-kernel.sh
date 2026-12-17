#### piped alias-expanded line that ends in a pipe waits for the next line
## stdin
alias ll='echo LL'
ll a |
cat
echo done

#### piped line that ends in a backslash continues on the next line
## stdin
echo a \
  b
printf '%s\n' x\\
echo done
