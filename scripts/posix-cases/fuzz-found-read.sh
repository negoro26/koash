#### read-t0-returns-zero-when-input-available
read -t 0 < /dev/null; echo rc=$?
printf 'line\n' > in.txt
read -t 0 < in.txt; echo rc=$?

#### read-t0-does-not-consume-input
printf 'line\n' > in.txt
exec 3< in.txt
read -t 0 <&3; echo rc=$?
read -r first <&3
echo "[$first]"

#### read-t0-unavailable-returns-one
mkfifo p
exec 4<>p
read -t 0 <&4; echo rc=$?
exec 4>&-