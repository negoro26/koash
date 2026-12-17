#### ps -p lists exactly the requested process
[ "$(ps -p $$ -o pid= | tr -d ' ')" = "$$" ] && echo same
ps -p $$ -o pid= | wc -l | tr -d ' '

#### ps with BSD-style operands runs the system ps
ps aux | head -n 1 | tr -s ' ' | cut -d' ' -f1
ps -o pid | head -n 1 | tr -d ' '

#### ps -e lists processes with the system header
ps -e -o pid | head -n 1 | tr -d ' '
