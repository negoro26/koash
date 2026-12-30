#### mv refuses a trailing slash on what is no directory
echo KEEP > f; echo other > g; mkdir t d; echo keep > t/k; ln -s t l
mv g f/ 2> /dev/null; echo $?; mv g new/ 2> /dev/null; echo $?; mv l/ m 2> /dev/null; echo $?; mv f/ m 2> /dev/null; echo $?
cat f g l/k; mv g d/; echo $?; mv d/ e/; echo $?; mv t/ u; echo $?; mv l m; echo $?; cat e/g u/k; [ -L m ] && echo link
