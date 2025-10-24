# creating a toy lsm database

my goal with this project is to build a small example of an LSM based database to better understand how it works, and to document the steps i take, so that anyone can follow along and build an LSM tree.

the inspiration for how i chose to break up the early chapters comes largely from Designing Data Intensive Applications, namely how they build up to the concept of an LSM tree database.

## chapter 1 - a big file

in this first portion, we simply have a large file that stores key - value pairs. we append to the end for inserts, and scan in reverse order to lookup keys

writes are consistenly quick, while reads get generally worse with more records added.

however, implementation is as easy as can be!

