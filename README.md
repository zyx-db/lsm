# creating a toy lsm database

my goal with this project is to build a small example of an LSM based database to better understand how it works, and to document the steps i take, so that anyone can follow along and build an LSM tree.

the inspiration for how i chose to break up the early chapters comes largely from Designing Data Intensive Applications, namely how they build up to the concept of an LSM tree database.

## chapter 1 - a big file

in this first portion, we simply have a large file that stores key - value pairs. we append to the end for inserts, and scan in reverse order to lookup keys

writes are consistenly quick, while reads get generally worse with more records added.

however, implementation is as easy as can be!

## chapter 2 - in memory caching

moving forward we want to make reads a lot faster by avoiding searching the log file on every read. we accomplish this with an in memory data structure to help index the content. 

also, we have to remember to read the data from our file on startup! otherwise some of our data will be innacessible.

this way writes are still fast and reads are super fast as well, but now we run into the issue of possibly running out of memory for large databases.

now we need to work on some way of persisting the data while only keeping some of it in memory. we want to keep data we think will be used soon.

## chapter 3 - sorted log files

talk about
 - disks r bad for random reads
 - sparse indexes (binary search for block boundaries)
 - solving limited memory problem
 - solving slow linear scan problem
 - issue still with scans for nonexistent keys (hinting at bloom filters)
