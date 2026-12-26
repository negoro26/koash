#### printf-time-formats-an-epoch
printf '%(%Y-%m-%d %H:%M:%S)T\n' 0 1700000000 -3
printf '%(%a, %d %b %Y)T|%(%D %e %j %U %w %p)T\n' 1700000000 100000000
printf '[%(%Z %z)T]\n' 0

#### printf-time-now-start-and-missing-argument
printf '%(%Y)T\n' -1 -2
printf '%(%Y)T|%(%Y)T\n' 1
printf '%(%Y)T|%d|\n' 1
y=$(printf '%(%Y)T'); [[ $y == 20* ]] && echo year

#### printf-time-shell-start-is-fixed
sleep 1.1
start=$(printf '%(%s)T' -2)
now=$(printf '%(%s)T' -1)
(( now > start )) && echo later
(( now - start == SECONDS || now - start == SECONDS + 1 || now - start == SECONDS - 1 )) && echo seconds-agree

#### printf-time-empty-format-and-argument
printf '%()T|%(%)T|%(%%)T|%(abc)T\n' 0 0 0 0
printf '%(%Y)T\n' ''; echo rc=$?

#### printf-time-width-precision-and-star
printf '%12(%H:%M)T|%-12(%H:%M)T|%.3(%A)T|%5.2(%H)T|%0(%H)T\n' 3600 3600 3600 0 0
printf '%*(%H)T|\n' 5 0

#### printf-time-argument-forms
printf '%(%s)T\n' 0x10 "'a" 5 08 abc 1e3; echo rc=$?
printf '%(%Y)T\n' 99999999999999999999 9223372036854775807 -9223372036854775808; echo rc=$?

#### printf-time-nested-parentheses-and-long-results
printf '%(%H (%M))T|\n' 3600
printf '%(%A%A%A%A%A%A%A%A%A%A%A%A%A%A%A%A%A%A)T|\n' 0
printf '%(%Y\n%m)T|\n' 0

#### printf-time-invalid-conversion
printf '%lT\n' 0; echo rc=$?
printf '%(%H)lT\n' 0; echo rc=$?

#### printf-time-assigns-to-a-variable
printf -v v '%(%Y-%m)T' 86400000; echo "v=$v"

#### printf-time-session-time-zone-equal-to-the-process-one
TZ=UTC; printf '%(%H %Z)T\n' 3600
TZ=UTC printf '%(%H %Z)T\n' 7200
export TZ=UTC; printf '%(%H %Z)T\n' 10800

#### printf-time-refuses-a-session-time-zone-koa-did-not-start-with
## koa-divergence: koa cannot change the time zone inside a session and refuses a TZ that differs from its own; bash follows TZ
## koa-stdout: rc=1
## koa-stdout: rc=1
## koa-stdout: rc=1
## koa-status: 0
TZ=Asia/Tokyo; printf '%(%H %Z)T\n' 0; echo rc=$?
TZ=America/New_York printf '%(%H %Z)T\n' 0; echo rc=$?
unset TZ; printf '%(%H)T\n' 0; echo rc=$?
