#!/bin/sh
set -eu
stty -echo

# Each input acknowledges the preceding report, so a test can inspect it first.
printf '\033]7501;state=idle:app=fixture\007'
printf '\033]7501;state=blocked:msg=invalid\007OSC_IDLE\r\n'
IFS= read -r ack
printf '\033]7501;state=working:app=fixture:progress=25\033\\OSC_WORKING\r\n'
IFS= read -r ack
printf '\033]7501;state=blocked:kind=question:app=fixture:msg=Q29udGludWUgZml4dHVyZT8=\007OSC_BLOCKED\r\n'
IFS= read -r ack
printf '\033]7501;state=done:app=fixture\033\\OSC_DONE\r\n'
IFS= read -r ack
printf '\033]7501;state=clear\007OSC_CLEAR\r\n'
IFS= read -r ack
