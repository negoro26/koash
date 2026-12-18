#### echo-to-a-full-device
echo x > /dev/full; echo $?

#### printf-to-a-full-device
printf %s x > /dev/full; echo $?

#### ls-to-a-full-device
ls / > /dev/full 2>/dev/null || echo failed

#### cat-to-a-full-device
echo f > f; cat f > /dev/full 2>/dev/null || echo failed

#### echo-to-a-closed-descriptor
echo x >&-; echo $?

#### pipeline-stage-to-a-full-device
echo x | cat > /dev/full 2>/dev/null; echo ${PIPESTATUS[@]}

#### full-device-does-not-stop-the-script
echo x > /dev/full 2>/dev/null
echo after

#### full-device-inside-a-loop
for i in 1 2 3; do echo $i > /dev/full 2>/dev/null; echo "$i:$?"; done

#### stderr-redirected-to-a-full-device-hides-the-report
echo x > /dev/full 2> /dev/full; echo $?

#### successful-write-keeps-status-zero
echo x > /dev/null; echo $?
