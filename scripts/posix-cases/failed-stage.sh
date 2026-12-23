#### a stage whose words fail to expand reports one error and the pipeline goes on
{ echo $((1/0)) | wc -c; } 2>&1 | wc -l
{ echo hi | echo ${x?no}; } 2>&1 | wc -l
{ echo $((1/0)) | cat | wc -c; } 2>/dev/null
echo $((1/0)) 2>/dev/null | cat; echo "${PIPESTATUS[@]}"; echo hi | echo $((1/0)) | cat; echo "${PIPESTATUS[@]}"
set -o pipefail; echo $((1/0)) | cat; echo $?
